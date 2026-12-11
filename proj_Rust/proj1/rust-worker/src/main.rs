// Sang Bước 5 (Bước cuối của Boss Project): Gắn thông số RAM thật (sysinfo) + Tự động kết nối lại (Auto-Reconnect).

// Một Worker chạy thực tế không bao giờ được phép tự tắt khi Master khởi động lại hay rớt mạng giữa chừng. Ở bước cuối này, ta bọc phiên làm việc vào một vòng lặp tự phục hồi và thay con số RAM giả lập bằng dữ liệu thật từ nhân OS.

use futures_util::{SinkExt, StreamExt}; //Cấp .send() và .next() cho kết nối WebSocket phía Worker.
use rust_worker::protocol::Packet; //Nạp định nghĩa gói tin JSON.
use std::process::Stdio; //Nạp cấu hình luồng xuất nhập (Stdio::piped()) để bắt log tiến trình con.
use std::time::Duration; //Nạp kiểu khoảng thời gian (Duration::from_secs(3
use sysinfo::System; //Nạp bộ đọc thông số phần cứng/OS.
use tokio::io::{AsyncBufReadExt, BufReader}; //Nạp bộ đọc dữ liệu theo từng dòng bất đồng bộ (.lines(), .next_line().await).
use tokio::process::Command; //Nạp công cụ chạy lệnh OS bất đồng bộ của Tokio.
use tokio::sync::mpsc; //Nạp kênh truyền tin nội bộ nhiều-người-gửi, một-người-nhận.
use tokio::time::{interval, sleep}; //Nạp đồng hồ lặp định kỳ (interval) và hàm ngủ bất đồng bộ (sleep).
use tokio_tungstenite::connect_async; //
use tokio_tungstenite::tungstenite::Message; //Nạp hàm kết nối ngược WebSocket và kiểu Message.

//Điểm khởi chạy bất đồng bộ của Worker
#[tokio::main]
async fn main() {
    let url = "ws://127.0.0.1:18090"; //Địa chỉ WebSocket của Master.
    let worker_id = format!("worker-{}", std::env::consts::OS); //Tự động tạo tên định danh theo hệ điều hành (worker-windows hoặc worker-linux).
    let mut sys = System::new(); //Khởi tạo bộ khung sysinfo rỗng (không quét toàn bộ tiến trình/ổ đĩa nên cực kỳ nhẹ).

    // Vòng lặp ngoài: Đảm bảo Worker luôn tự kết nối lại khi mất mạng hoặc Master restart
    loop {
        println!("[Worker] Đang kết nối tới {}...", url); //Báo trạng thái bắt đầu quay số tới Master.
        //Thử kết nối WebSocket tới Master:
        let (mut ws, _) = match connect_async(url).await {
            Ok(conn) => conn, //Thành công thì lấy cặp kết nối gán vào (mut ws, _).
            Err(e) => {
                println!("[Worker] Chưa thấy Master ({}). Thử lại sau 3s...", e);
                sleep(Duration::from_secs(3)).await;
                continue;
            }
        };
        println!("[Worker] Đã thông kết nối với Master!");

        // Gửi gói báo danh Tạo gói báo danh (.clone() vì worker_id còn dùng lại ở các vòng sau).
        let reg = Packet::Register {
            worker_id: worker_id.clone(),
            os: std::env::consts::OS.into(),
        };
        //Gửi gói báo danh; nếu vừa kết nối xong đã đứt ngay thì quay lại đầu vòng lặp.
        if ws.send(Message::Text(serde_json::to_string(&reg).unwrap().into())).await.is_err() {
            continue;
        }

        //Tạo kênh nội bộ sức chứa 100 gói tin để các task chạy lệnh ngầm đẩy log ra ngoài.
        let (out_tx, mut out_rx) = mpsc::channel::<Packet>(100);
        //Tạo bộ đếm nhịp 3 giây gửi Heartbeat một lần.
        let mut nhip_tim = interval(Duration::from_secs(3));

        // Vòng lặp trong: Phiên làm việc hiện tại
        loop {
            tokio::select! {
                _ = nhip_tim.tick() => {
                    // Đọc thông số RAM thực tế từ nhân OS (chỉ quét bộ nhớ nên cực nhẹ)
                    sys.refresh_memory(); //Chỉ cập nhật đúng thông số RAM từ nhân OS (tốn dưới 0.1ms).
                    //Đổi dung lượng RAM đang dùng từ Byte sang Megabyte.
                    let ram_used_mb = sys.used_memory() / 1024 / 1024;

                    //Đóng gói nhịp tim kèm RAM thật.
                    let hb = Packet::Heartbeat {
                        worker_id: worker_id.clone(),
                        ram_used_mb,
                    };

                    //Gửi lên Master; nếu lỗi đường truyền thì break thoát khỏi vòng lặp trong.
                    if ws.send(Message::Text(serde_json::to_string(&hb).unwrap().into())).await.is_err() {
                        println!("[Worker] Mất kết nối tới Master!");
                        break; // Thoát vòng trong -> vòng ngoài tự reconnect sau 3s
                    }
                }

                Some(pkt) = out_rx.recv() => {
                    //Nhận gói tin log pkt từ task con đẩy vào kênh nội bộ và chuyển thành JSON.
                    let json = serde_json::to_string(&pkt).unwrap();
                    if ws.send(Message::Text(json.into())).await.is_err() {
                        break;
                    }
                }

                msg = ws.next() => { //Nhận tin nhắn từ Master
                    match msg {
                        Some(Ok(Message::Text(text))) => {
                            //Giải mã gói lệnh.
                            if let Ok(Packet::ExecTask { task_id, cmd, args }) = serde_json::from_str(&text) {
                                //Nhân bản đầu gửi của kênh nội bộ.
                                let tx = out_tx.clone();
                                //Đẩy việc chạy lệnh sang một task riêng để không làm chậm nhịp gửi
                                tokio::spawn(async move {
                                    chay_lenh_va_stream(task_id, cmd, args, tx).await;
                                });
                            }
                        }
                        //Bỏ qua các frame kỹ thuật (Ping/Pong) của WebSocket.
                        Some(Ok(_)) => {}
                        _ => {
                            println!("[Worker] Master đã đóng kết nối!");
                            break;
                        }
                    }
                }
            }
        }

        println!("[Worker] Chuẩn bị kết nối lại sau 3 giây...");
        sleep(Duration::from_secs(3)).await;
    }
}

//Nhận thông tin lệnh và đầu gửi kênh nội bộ tx.
async fn chay_lenh_va_stream(task_id: String, cmd: String, args: Vec<String>, tx: mpsc::Sender<Packet>) {
    //Khởi chạy tiến trình OS bất đồng bộ và nối ống nghe stdout:
    let mut child = match Command::new(&cmd).args(&args).stdout(Stdio::piped()).spawn() {
        Ok(c) => c,
        //Nếu gõ sai tên lệnh (ví dụ lệnh không tồn tại), gửi ngay báo lỗi với is_done: true về Master rồi kết thúc hàm.
        Err(e) => {
            let _ = tx.send(Packet::TaskOutput {
                task_id,
                line: format!("Lỗi khởi chạy '{}': {}", cmd, e),
                is_done: true,
            }).await;
            return;
        }
    };

    //Nhấc ống stdout ra khỏi child.
    if let Some(stdout) = child.stdout.take() {
        //Bọc bộ đệm để tách dữ liệu đầu ra theo từng dòng.
        let mut lines = BufReader::new(stdout).lines();
        //Chờ bất đồng bộ từng dòng chữ tiến trình con in ra:
        while let Ok(Some(line)) = lines.next_line().await {
            if !line.trim().is_empty() {
                //Đẩy ngay dòng vừa đọc được vào kênh nội bộ (is_done: false) để Nhánh 2 bắn về Master tức thì.
                let _ = tx.send(Packet::TaskOutput {
                    task_id: task_id.clone(),
                    line,
                    is_done: false,
                }).await;
            }
        }
    }

    //Đợi tiến trình con kết thúc hẳn và lấy chuỗi mã thoát (ví dụ exit code: 0).
    let status = child.wait().await.map(|s| s.to_string()).unwrap_or_default();
    //Gửi gói tin chốt hạ (is_done: true) báo cho Master biết lệnh đã chạy xong hoàn toàn.
    let _ = tx.send(Packet::TaskOutput {
        task_id,
        line: format!("Hoàn tất ({})", status),
        is_done: true,
    }).await;
}
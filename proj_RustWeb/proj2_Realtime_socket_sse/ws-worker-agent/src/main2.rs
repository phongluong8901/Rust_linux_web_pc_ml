// Sang Bước 2: Gửi Heartbeat định kỳ bằng tokio::select! và tokio::time::interval.

// Không cần sửa Cargo.toml vì tokio đã bật features = ["full"] (có sẵn tokio::time). Điểm khác quan trọng so với Bước 1 là đổi while let sang loop { tokio::select! { ... } } và bắt thêm nhánh None để vòng lặp thoát gọn khi luồng TCP đóng hẳn mà không gửi frame Close.

use futures_util::{SinkExt, StreamExt};
use std::time::{Duration, Instant}; // [M] Nhập Duration (chu kỳ gửi) và Instant (đo thời gian chạy)
use tokio::time::{self, MissedTickBehavior}; // [M] Nhập bộ hẹn giờ định kỳ của Tokio
use tokio_tungstenite::{connect_async, tungstenite::Message};

#[tokio::main]
async fn main() {
    let url = "ws://127.0.0.1:3000/ws/rust-worker-01";
    println!("[Worker] Dang ket noi toi {}...", url);

    let (ws_stream, _) = connect_async(url)
        .await
        .expect("Khong ket noi duoc toi Hub (hay bat ws-control-hub truoc!)");

    println!("[Worker] Da ket noi thanh cong toi Hub!");
    let (mut write, mut read) = ws_stream.split();

    write
        .send(Message::Text("Worker rust-worker-01 san sang!".into()))
        .await
        .expect("Gui tin chao that bai");

    let started_at = Instant::now(); // [M] Lưu mốc khởi động để tính uptime
    let mut seq: u64 = 0; // [M] Bộ đếm số thứ tự gói heartbeat
    let mut heartbeat = time::interval(Duration::from_secs(5)); // [M] Hẹn giờ bắn heartbeat mỗi 5 giây
    heartbeat.set_missed_tick_behavior(MissedTickBehavior::Skip); // [M] Bỏ qua nhịp lỡ nếu bận, tránh gửi dồn

    loop { // [M] Vòng lặp vô hạn để select! nghe đồng thời luồng đọc và bộ hẹn giờ
        tokio::select! { // [M] Chờ sự kiện nào tới trước (lệnh từ Hub hoặc nhịp 5 giây)
            msg_opt = read.next() => { // [M] Nhánh 1: Đọc gói tin từ Hub gửi xuống
                match msg_opt { // [M] Phân loại Option<Result<Message, Error>>
                    Some(Ok(Message::Text(text))) => { // [M] Nhận được lệnh văn bản từ Hub
                        println!("[Worker] Nhan lenh tu Hub: {}", text);
                        let ack = format!("Da nhan lenh: {}", text);
                        if write.send(Message::Text(ack.into())).await.is_err() {
                            break;
                        }
                    }
                    Some(Ok(Message::Close(_))) | None => { // [M] Hub đóng kết nối hoặc luồng TCP kết thúc
                        println!("[Worker] Hub da dong ket noi.");
                        break;
                    }
                    Some(Err(e)) => { // [M] Lỗi mạng khi đang đọc socket
                        println!("[Worker] Loi ket noi: {}", e);
                        break;
                    }
                    _ => {}
                }
            }
            _ = heartbeat.tick() => { // [M] Nhánh 2: Đến chu kỳ 5 giây thì gửi nhịp tim lên Hub
                seq += 1; // [M] Tăng số thứ tự gói tin
                let hb = format!("heartbeat seq={} uptime={}s", seq, started_at.elapsed().as_secs()); // [M] Tạo chuỗi heartbeat kèm uptime
                if write.send(Message::Text(hb.into())).await.is_err() { // [M] Đẩy heartbeat qua WebSocket; lỗi thì thoát
                    println!("[Worker] Mat ket noi khi gui heartbeat."); // [M] Ghi log rớt mạng
                    break; // [M] Thoát vòng lặp
                }
                println!("[Worker] Da gui heartbeat #{}", seq); // [M] In log xác nhận ở terminal Worker
            }
        }
    }
}

// 2. Chạy và kiểm tra song song Heartbeat + nhận lệnh
// Terminal 1 (chạy ws-control-hub):

// PowerShell


// cd D:\A_Self_Proj\learn_os\proj_RustWeb\proj2_realtime\ws-control-hub
// cargo run
// Terminal 2 (mở luồng SSE để xem nhịp tim đẩy lên theo thời gian thực):

// PowerShell


// curl.exe -N http://127.0.0.1:3000/events
// Terminal 3 (chạy ws-worker-agent):

// PowerShell


// cd D:\A_Self_Proj\learn_os\proj_RustWeb\proj2_realtime\ws-worker-agent
// cargo run
// Nhịp đầu tiên của time::interval bắn ngay lúc khởi động (seq=1 uptime=0s), sau đó cứ 5 giây lại xuất hiện thêm một dòng data: [rust-worker-01] heartbeat seq=... ở Terminal 2. Trong lúc chờ giữa hai nhịp, gửi thử lệnh POST /workers/rust-worker-01/command vẫn đi vào Nhánh 1 ngay mà không phải đợi hết 5 giây

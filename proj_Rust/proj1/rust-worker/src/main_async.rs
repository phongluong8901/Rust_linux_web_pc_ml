// Sang Bước 4: Thực thi lệnh OS bất đồng bộ (tokio::process::Command) và stream log từng dòng về Master.

// Nếu chạy lệnh mất 4–5 giây trực tiếp bên trong tokio::select!, Worker sẽ bị kẹt và lỡ nhịp gửi Heartbeat. Giải pháp chuẩn là: hễ nhận được ExecTask, Worker đẩy việc đó sang một tokio::spawn riêng và dùng một kênh nội bộ (tokio::sync::mpsc) để bắn từng dòng log về nhánh gửi WebSocket.
use futures_util::{SinkExt, StreamExt};
use rust_worker::protocol::Packet;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, BufReader}; // [MỚI] Đọc từng dòng bất đồng bộ
use tokio::process::Command; // [MỚI] Command phiên bản async của Tokio
use tokio::sync::mpsc; // [MỚI] Kênh nội bộ gom gói tin từ các task con gửi ra WebSocket
use tokio::time::interval;
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::Message;

#[tokio::main]
async fn main() {
    let worker_id = "worker-win-01";
    let (mut ws, _) = connect_async("ws://127.0.0.1:18090")
        .await
        .expect("Không kết nối được tới Master");

    // 1. Báo danh với Master
    let reg = Packet::Register {
        worker_id: worker_id.into(),
        os: std::env::consts::OS.into(),
    };
    ws.send(Message::Text(serde_json::to_string(&reg).unwrap().into()))
        .await
        .unwrap();

    // 2. Tạo kênh nội bộ: nhiều task con cùng đẩy Packet vào `out_tx`, vòng lặp chính lấy từ `out_rx`
    let (out_tx, mut out_rx) = mpsc::channel::<Packet>(100);
    let mut nhip_tim = interval(Duration::from_secs(3));

    loop {
        tokio::select! {
            // Nhánh 1: Gửi Heartbeat định kỳ
            _ = nhip_tim.tick() => {
                let hb = Packet::Heartbeat {
                    worker_id: worker_id.into(),
                    ram_used_mb: 128,
                };
                if ws.send(Message::Text(serde_json::to_string(&hb).unwrap().into())).await.is_err() {
                    break;
                }
            }

            // Nhánh 2: Có gói tin log từ task con đẩy ra -> bắn ngay qua WebSocket về Master
            Some(pkt) = out_rx.recv() => {
                let json = serde_json::to_string(&pkt).unwrap();
                if ws.send(Message::Text(json.into())).await.is_err() {
                    break;
                }
            }

            // Nhánh 3: Nhận lệnh từ Master -> giao cho một task riêng xử lý
            msg = ws.next() => {
                match msg {
                    Some(Ok(Message::Text(text))) => {
                        if let Ok(Packet::ExecTask { task_id, cmd, args }) = serde_json::from_str(&text) {
                            println!("[Worker] Bắt đầu chạy task [{}]: {} {:?}", task_id, cmd, args);
                            let tx = out_tx.clone();

                            tokio::spawn(async move {
                                chay_lenh_va_stream(task_id, cmd, args, tx).await;
                            });
                        }
                    }
                    Some(Ok(_)) => {}
                    _ => break,
                }
            }
        }
    }
}

// Hàm chạy tiến trình OS và đẩy từng dòng stdout vào kênh `tx`
async fn chay_lenh_va_stream(task_id: String, cmd: String, args: Vec<String>, tx: mpsc::Sender<Packet>) {
    let mut child = match Command::new(&cmd).args(&args).stdout(Stdio::piped()).spawn() {
        Ok(c) => c,
        Err(e) => {
            let _ = tx.send(Packet::TaskOutput {
                task_id,
                line: format!("Lỗi khởi chạy '{}': {}", cmd, e),
                is_done: true,
            }).await;
            return;
        }
    };

    if let Some(stdout) = child.stdout.take() {
        let mut lines = BufReader::new(stdout).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            if !line.trim().is_empty() {
                let _ = tx.send(Packet::TaskOutput {
                    task_id: task_id.clone(),
                    line,
                    is_done: false,
                }).await;
            }
        }
    }

    let status = child.wait().await.map(|s| s.to_string()).unwrap_or_default();
    let _ = tx.send(Packet::TaskOutput {
        task_id,
        line: format!("Hoàn tất ({})", status),
        is_done: true,
    }).await;
}

// tokio::process::Command vs std::process::Command (ở Project 3): Phiên bản của Tokio cho phép gọi .wait().await và lines.next_line().await mà không chiếm giữ OS thread, giúp một Worker chạy song song hàng chục lệnh nặng cùng lúc.

// Mô hình Fan-In với tokio::sync::mpsc: Đường ống WebSocket ws chỉ thuộc quyền sở hữu của vòng lặp main. Nhờ nhân bản out_tx.clone() đưa vào các tokio::spawn, mọi task con đều gửi được log ra ngoài thông qua Nhánh 2 của select! mà không cần dùng khóa Mutex.

// Cờ is_done: bool: Giúp Master phân biệt chính xác đâu là dòng log trung gian đang chảy (false) và đâu là gói tin báo hiệu lệnh đã chạy xong hẳn (true).
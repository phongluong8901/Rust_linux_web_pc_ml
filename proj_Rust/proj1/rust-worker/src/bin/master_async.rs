use futures_util::{SinkExt, StreamExt};
use rust_worker::protocol::Packet;
use tokio::net::TcpListener;
use tokio_tungstenite::accept_async;
use tokio_tungstenite::tungstenite::Message;

#[tokio::main]
async fn main() {
    let listener = TcpListener::bind("127.0.0.1:18090").await.unwrap();
    println!("[Master] Đang chờ Worker tại ws://127.0.0.1:18090...");

    let (stream, _) = listener.accept().await.unwrap();
    let mut ws = accept_async(stream).await.unwrap();

    while let Some(Ok(Message::Text(text))) = ws.next().await {
        match serde_json::from_str::<Packet>(&text) {
            Ok(Packet::Register { worker_id, os }) => {
                println!("[Master] Worker '{}' (OS: {}) đã đăng ký!", worker_id, os);

                // Giao lệnh ping 4 gói tin để thấy rõ log stream từng giây một
                let args = if os == "windows" {
                    vec!["-n".into(), "4".into(), "127.0.0.1".into()]
                } else {
                    vec!["-c".into(), "4".into(), "127.0.0.1".into()]
                };

                let task = Packet::ExecTask {
                    task_id: "task-ping-01".into(),
                    cmd: "ping".into(),
                    args,
                };
                ws.send(Message::Text(serde_json::to_string(&task).unwrap().into()))
                    .await
                    .unwrap();
            }
            Ok(Packet::TaskOutput { task_id, line, is_done }) => {
                if is_done {
                    println!("[Master] Task [{}] KẾT THÚC: {}", task_id, line);
                } else {
                    println!("  [Log {}] {}", task_id, line);
                }
            }
            Ok(Packet::Heartbeat { worker_id, ram_used_mb }) => {
                println!("[Master] Heartbeat từ {} (RAM: {} MB)", worker_id, ram_used_mb);
            }
            _ => {}
        }
    }
}
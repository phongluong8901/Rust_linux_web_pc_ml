use futures_util::{SinkExt, StreamExt}; //Nạp trait SinkExt (cấp hàm .send()) và StreamExt (cấp hàm .next()) cho đường ống WebSocket.
use rust_worker::protocol::Packet; //Nạp khuôn mẫu gói tin JSON Packet dùng chung từ src/protocol.rs.
use tokio::net::TcpListener; //Nạp công cụ mở cổng mạng TCP.
use tokio_tungstenite::accept_async; //Nạp hàm bắt tay nâng cấp kết nối TCP lên WebSocket.
use tokio_tungstenite::tungstenite::Message; //Nạp kiểu gói tin Message của WebSocket.

//Khởi động bộ điều phối bất đồng bộ Tokio.
#[tokio::main]
async fn main() {
    let listener = TcpListener::bind("127.0.0.1:18090").await.unwrap();
    println!("[Master] Sẵn sàng tại ws://127.0.0.1:18090 (Hỗ trợ nhiều Worker & Reconnect)...");

    //Vòng lặp vô tận của tổng đài Master: đón xong Worker này lại quay ra chờ Worker khác (hoặc chờ chính Worker cũ kết nối lại).
    loop {
        //Đứng chờ 1 kết nối TCP gọi tới, tách ra luồng TCP thô stream và địa chỉ addr.
        let (stream, addr) = listener.accept().await.unwrap();

        //Tạo một Async Task riêng cho từng Worker, giúp Master quản lý hàng trăm Worker cùng lúc mà không bị chặn lẫn nhau.
        tokio::spawn(async move {
            //Nâng cấp TCP lên WebSocket. Dùng match thay cho .unwrap() để nếu có ai kết nối nhầm giao thức (ví dụ mở bằng trình duyệt HTTP thường), task này chỉ return thoát nhẹ nhàng chứ không làm sập cả Master.
            let mut ws = match accept_async(stream).await {
                Ok(ws) => ws,
                Err(_) => return,
            };

            //Chờ tin nhắn tiếp theo từ Worker, bóc 3 lớp hộp (Option -> Result -> Message::Text) để lấy chuỗi JSON text.
            while let Some(Ok(Message::Text(text))) = ws.next().await {
                //Giải mã chuỗi JSON text thành enum Packet.
                match serde_json::from_str::<Packet>(&text) {
                    //Nếu là gói báo danh
                    Ok(Packet::Register { worker_id, os }) => {
                        //In tên Worker, hệ điều hành và địa chỉ IP:Port.
                        println!("\n[+] Worker '{}' ({} - {}) đã online!", worker_id, os, addr);

                        //Master tự động chọn cờ -n (nếu Worker là Windows) hoặc -c (nếu là Linux) để ping 3 gói tin.
                        let args = if os == "windows" {
                            vec!["-n".into(), "3".into(), "127.0.0.1".into()]
                        } else {
                            vec!["-c".into(), "3".into(), "127.0.0.1".into()]
                        };
                        //Tạo gói lệnh kiểm tra sức khỏe health-check.
                        let task = Packet::ExecTask {
                            task_id: "health-check".into(),
                            cmd: "ping".into(),
                            args,
                        };
                        //Nén task thành JSON và gửi xuống Worker. Viết let _ = ... để bỏ qua lỗi nếu Worker vừa ngắt mạng đúng lúc gửi.
                        let _ = ws.send(Message::Text(serde_json::to_string(&task).unwrap().into())).await;
                    }

                    //Nếu là gói kết quả thực thi lệnh từ Worker gửi về:
                    Ok(Packet::TaskOutput { task_id, line, is_done }) => {
                        if is_done {
                            println!("  [{}] Hoàn tất: {}", task_id, line);
                        } else {
                            println!("  [{}] {}", task_id, line);
                        }
                    }
                    //Nếu là gói nhịp tim:
                    Ok(Packet::Heartbeat { worker_id, ram_used_mb }) => {
                        //In dung lượng RAM thật của máy Worker lên màn hình Master.
                        println!("[Heartbeat] {} | RAM hệ thống đang dùng: {} MB", worker_id, ram_used_mb);
                    }
                    _ => {}
                }
            }
            println!("[-] Worker từ {} đã ngắt kết nối.", addr);
        });
    }
}
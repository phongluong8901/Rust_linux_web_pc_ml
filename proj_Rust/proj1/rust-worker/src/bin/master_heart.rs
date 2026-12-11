use futures_util::{SinkExt, StreamExt};
use rust_worker::protocol::Packet; //Lấy đúng khuôn mẫu Packet vừa định nghĩa ở src/protocol.rs vào để dùng. (Các dòng use còn lại giống hệt Bước 1).
use tokio::net::TcpListener;
use tokio_tungstenite::accept_async;
use tokio_tungstenite::tungstenite::Message;

#[tokio::main]
async fn main() {
    let listener = TcpListener::bind("127.0.0.1:18090").await.unwrap(); //Mở cổng 18090 chờ Worker gọi tới.
    println!("[Master] Đang chờ Worker tại ws://127.0.0.1:18090...");

    //Đón kết nối TCP từ Worker. Dấu _ ở vị trí thứ hai nghĩa là bỏ qua thông tin địa chỉ IP:Port của Worker vì ở bước này chưa cần in ra.
    let (stream, _) = listener.accept().await.unwrap();
    //Nâng cấp đường ống TCP thành đường ống WebSocket ws.
    let mut ws = accept_async(stream).await.unwrap();

    //Some(...): Kết nối chưa bị đóng.
    // Ok(...): Không bị lỗi đường truyền.
    //Message::Text(text): Gói tin đúng là dạng văn bản, lấy luôn chuỗi JSON bên trong gán vào biến text.
    while let Some(Ok(Message::Text(text))) = ws.next().await {
        // Giải mã chuỗi JSON nhận được thành enum Packet của Rust
        match serde_json::from_str::<Packet>(&text) {
            //Ok(Packet::Register { worker_id, os }) => {
            // Nếu dịch thành công và trường "type" trong JSON đúng là "register", Rust tự động bóc luôn 2 giá trị bên trong ra thành 2 biến worker_id và os để dùng ngay.
            Ok(Packet::Register { worker_id, os }) => {
                println!("[Master] Worker '{}' (OS: {}) đã đăng ký!", worker_id, os);

                // Đóng gói một lệnh giao việc thành JSON và gửi xuống Worker
                //Tạo một gói tin giao lệnh chạy whoami. Hàm .into() biến chuỗi tĩnh "task-01" thành String; còn vec![] tạo một mảng tham số rỗng.
                let task = Packet::ExecTask {
                    task_id: "task-01".into(),
                    cmd: "whoami".into(),
                    args: vec![],
                };
                //let json = serde_json::to_string(&task).unwrap();
                // Nén gói tin task thành chuỗi JSON một dòng.
                let json = serde_json::to_string(&task).unwrap();
                //Bắn chuỗi JSON đó qua đường ống WebSocket xuống cho Worker.
                ws.send(Message::Text(json.into())).await.unwrap();
            }
            Ok(other) => println!("[Master] Nhận gói tin khác: {:?}", other),
            Err(e) => println!("[Master] Gói tin JSON không hợp lệ: {}", e),
        }
    }
}
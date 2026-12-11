use futures_util::{SinkExt, StreamExt}; //Nạp 2 bộ kỹ năng (trait) cho đường ống bất đồng bộ: SinkExt cấp hàm .send() (để đẩy tin nhắn đi) và StreamExt cấp hàm .next() (để lấy từng tin nhắn đến).
use tokio::net::TcpListener; //Nạp công cụ mở cổng mạng TCP thô (giống Project 2).
use tokio_tungstenite::accept_async; //Nạp hàm "bắt tay" (handshake) để nâng cấp một kết nối TCP thô lên thành giao thức WebSocket.
use tokio_tungstenite::tungstenite::Message; //Nạp kiểu dữ liệu Message của WebSocket (gồm các dạng: tin nhắn chữ Text, dữ liệu nhị phân Binary, gói kiểm tra kết nối Ping/Pong, hoặc đóng kết nối Close).

//Khởi động bộ điều phối bất đồng bộ Tokio và cho phép dùng .await bên trong main.
#[tokio::main]
async fn main() {
    let listener = TcpListener::bind("127.0.0.1:18090").await.unwrap(); //Mở cổng 18090 trên máy cục bộ và chờ kết nối tới.
    println!("[Master] Đang chờ Worker kết nối tại ws://127.0.0.1:18090...");

    let (stream, addr) = listener.accept().await.unwrap(); //Đứng chờ 1 kết nối TCP gọi tới; khi có khách, tách ra thành đường ống TCP thô stream và địa chỉ IP:Port addr của Worker.
    println!("[Master] Worker đã kết nối từ: {}", addr);

    // Nâng cấp kết nối TCP thô lên thành WebSocket
    let mut ws = accept_async(stream).await.unwrap(); //Đưa đường ống TCP thô stream qua hàm accept_async để thực hiện thủ tục bắt tay HTTP Upgrade -> trả về đường ống WebSocket hoàn chỉnh lưu vào ws (cần mut vì ta sẽ đọc/ghi liên tục trên ống này).

    // Đọc tin nhắn từ Worker và gửi phản hồi lại
    //ws.next().await: Đứng chờ tin nhắn tiếp theo từ Worker gửi lên (trả về Option<Result<Message, Error>>).
    //Some(Ok(msg)): Bóc cùng lúc 2 lớp hộp — vừa kiểm tra kết nối chưa đóng (Some), vừa kiểm tra gói tin không bị lỗi mạng (Ok), rồi lấy lõi Message gán vào biến msg.
    // while let ...: Lặp liên tục chừng nào điều kiện trên còn đúng; hễ Worker ngắt kết nối (None), vòng lặp tự thoát êm đẹp.
    while let Some(Ok(msg)) = ws.next().await {
        if msg.is_text() { //Kiểm tra xem gói tin nhận được có phải dạng văn bản (Text) hay không (bỏ qua các gói điều khiển ngầm như Ping).
            println!("[Master nhận]: {}", msg);
            //"Master đã nhận tín hiệu!".into(): Chuyển chuỗi tĩnh &str thành kiểu chuỗi chuẩn của WebSocket (Utf8Bytes).
            // Message::Text(...): Đóng gói thành một frame tin nhắn văn bản của WebSocket.
            // ws.send(...).await.unwrap(): Bắn gói tin ngược về cho Worker và xác nhận gửi thành công.
            ws.send(Message::Text("Master đã nhận tín hiệu!".into())).await.unwrap();
        }
    }
}
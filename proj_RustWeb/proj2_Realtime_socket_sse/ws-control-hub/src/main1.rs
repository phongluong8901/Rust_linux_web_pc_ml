use axum::{
    // Nhập các thành phần từ Axum
    extract::ws::{Message, WebSocket, WebSocketUpgrade}, // Bộ nâng cấp HTTP -> WS và kiểu tin nhắn WS
    response::IntoResponse, // Trait chuyển đổi kiểu trả về thành HTTP Response
    routing::get, // Định tuyến phương thức GET (bắt tay WebSocket luôn bắt đầu bằng HTTP GET)
    Router,       // Bộ định tuyến chính của server
};
use tokio::net::TcpListener; // Lắng nghe kết nối TCP


async fn ws_handler(ws: WebSocketUpgrade) -> impl IntoResponse { // Handler đón request bắt tay WebSocket tại /ws
    ws.on_upgrade(handle_socket) // Chấp nhận nâng cấp giao thức và giao kết nối cho hàm handle_socket xử lý
}

async fn handle_socket(mut socket: WebSocket) { // Vòng lặp giữ kết nối sống với 1 client cụ thể
    println!("[Hub] Co 1 ket noi WebSocket moi!"); // In log khi client bắt tay thành công

    while let Some(Ok(msg)) = socket.recv().await { // Chờ nhận từng gói tin từ client gửi lên
        match msg { // Phân loại gói tin nhận được
            Message::Text(text) => { // Trường hợp client gửi chuỗi văn bản
                println!("[Hub] Nhan duoc: {}", text); // In nội dung nhận được ra terminal
                let reply = format!("Hub da nhan: {}", text); // Tạo chuỗi phản hồi
                if socket.send(Message::Text(reply.into())).await.is_err() { // Gửi ngược lại cho client; lỗi nghĩa là rớt mạng
                    break; // Thoát vòng lặp để đóng kết nối
                }
            }
            Message::Close(_) => { // Trường hợp client chủ động ngắt kết nối
                println!("[Hub] Client da dong ket noi."); // Ghi log ngắt kết nối
                break; // Thoát vòng lặp
            }
            _ => {} // Bỏ qua các gói tin hệ thống khác (Ping, Pong, Binary...)
        }
    }
}

#[tokio::main] // Khởi tạo runtime bất đồng bộ Tokio
async fn main() { // Điểm vào chính của server
    let app = Router::new() // Tạo Router mới
        .route("/ws", get(ws_handler)); // Gắn đường dẫn /ws cho hàm nâng cấp WebSocket

    let listener = TcpListener::bind("127.0.0.1:3000").await.unwrap(); // Mở cổng TCP 3000
    println!("WS Control Hub dang chay tai ws://127.0.0.1:3000/ws"); // In địa chỉ WebSocket
    axum::serve(listener, app).await.unwrap(); // Chạy server
}

// 4. Chạy và kiểm tra kết nối WebSocket
// Terminal 1:

// PowerShell


// cargo run
// Terminal 2 (mở trình duyệt bất kỳ, bấm F12 ➔ tab Console, gõ 3 dòng JS này để test trực tiếp):

// $ws = New-Object System.Net.WebSockets.ClientWebSocket
// $ct = [System.Threading.CancellationToken]::None
// $ws.ConnectAsync([Uri]"ws://127.0.0.1:3000/ws", $ct).Wait()

// # Gửi tin nhắn lên Hub
// $bytes = [System.Text.Encoding]::UTF8.GetBytes("Worker-01 xin chao!")
// $sendSeg = New-Object System.ArraySegment[byte] -ArgumentList @(,$bytes)
// $ws.SendAsync($sendSeg, [System.Net.WebSockets.WebSocketMessageType]::Text, $true, $ct).Wait()

// # Đọc phản hồi từ Hub
// $buf = New-Object byte[] 1024
// $recvSeg = New-Object System.ArraySegment[byte] -ArgumentList @(,$buf)
// $res = $ws.ReceiveAsync($recvSeg, $ct).Result
// [System.Text.Encoding]::UTF8.GetString($buf, 0, $res.Count)

// $ws.CloseAsync([System.Net.WebSockets.WebSocketCloseStatus]::NormalClosure, "bye", $ct).Wait()
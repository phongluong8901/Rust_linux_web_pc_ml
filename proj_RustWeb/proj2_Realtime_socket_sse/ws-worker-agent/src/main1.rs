use futures_util::{SinkExt, StreamExt}; // Nhập trait send() để gửi tin và next()/split() để đọc luồng
use tokio_tungstenite::{connect_async, tungstenite::Message}; // Hàm kết nối WS client và kiểu gói tin Message

#[tokio::main] // Khởi tạo runtime bất đồng bộ Tokio
async fn main() { // Điểm vào chính của Worker Agent
    let url = "ws://127.0.0.1:3000/ws/rust-worker-01"; // Địa chỉ endpoint WebSocket của Hub kèm ID của worker
    println!("[Worker] Dang ket noi toi {}...", url); // In log bắt đầu kết nối

    let (ws_stream, _) = connect_async(url) // Thực hiện bắt tay WebSocket tới Hub (bỏ qua HTTP response header)
        .await // Chờ kết nối hoàn tất
        .expect("Khong ket noi duoc toi Hub (hay bat ws-control-hub truoc!)"); // Dừng nếu Hub chưa chạy

    println!("[Worker] Da ket noi thanh cong toi Hub!"); // Báo đã thông kênh với Hub
    let (mut write, mut read) = ws_stream.split(); // Tách đôi socket thành đầu ghi (write) và đầu đọc (read) độc lập

    write // Dùng đầu ghi để gửi gói tin chào lên Hub
        .send(Message::Text("Worker rust-worker-01 san sang!".into())) // Đóng gói chuỗi thành WebSocket Text frame
        .await // Chờ gửi xong qua mạng
        .expect("Gui tin chao that bai"); // Dừng nếu gửi lỗi ngay lúc đầu

    while let Some(msg_res) = read.next().await { // Vòng lặp chờ đọc từng gói tin từ Hub đẩy xuống
        match msg_res { // Kiểm tra kết quả đọc từ luồng mạng
            Ok(Message::Text(text)) => { // Nhận được lệnh dạng văn bản từ Hub
                println!("[Worker] Nhan lenh tu Hub: {}", text); // In lệnh nhận được ra màn hình Worker
                let ack = format!("Da nhan lenh: {}", text); // Tạo tin nhắn xác nhận gửi ngược lại Hub
                if write.send(Message::Text(ack.into())).await.is_err() { // Đẩy xác nhận lên Hub; lỗi nghĩa là rớt mạng
                    break; // Thoát vòng lặp nếu không gửi được
                }
            }
            Ok(Message::Close(_)) => { // Trường hợp Hub chủ động đóng kết nối
                println!("[Worker] Hub da dong ket noi."); // Ghi log đóng kết nối
                break; // Thoát vòng lặp
            }
            Err(e) => { // Trường hợp đứt cáp hoặc Hub tắt đột ngột
                println!("[Worker] Loi ket noi: {}", e); // In chi tiết lỗi mạng
                break; // Thoát vòng lặp
            }
            _ => {} // Bỏ qua các gói tin hệ thống (Ping, Pong, Binary)
        }
    }
}

// 4. Chạy và kiểm tra 2 project Rust giao tiếp với nhau
// Terminal 1 (bật lại ws-control-hub ở thư mục ws-control-hub):

// PowerShell


// cd D:\A_Self_Proj\learn_os\proj_RustWeb\proj2_realtime\ws-control-hub
// cargo run
// Terminal 2 (chạy ws-worker-agent vừa viết):

// PowerShell


// cd D:\A_Self_Proj\learn_os\proj_RustWeb\proj2_realtime\ws-worker-agent
// cargo run
// Terminal 3 (bắn lệnh từ HTTP API của Hub xuống rust-worker-01):

// PowerShell


// Invoke-RestMethod -Uri "http://127.0.0.1:3000/workers/rust-worker-01/command" -Method Post -ContentType "application/json" -Body '{"command": "check_gpu_status"}'
// Nhìn sang Terminal 2 thấy [Worker] Nhan lenh tu Hub: check_gpu_status và Terminal 1 hiện [Hub <- rust-worker-01] Da nhan lenh: check_gpu_status là Bước 1 thông suốt.
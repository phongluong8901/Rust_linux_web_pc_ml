use tokio::io::copy_bidirectional; // [MỚI] Bơm dữ liệu 2 chiều tự động giữa 2 đường ống mạng
use tokio::net::{TcpListener, TcpStream}; // [MỚI] TcpStream dùng để chủ động gọi đi (đóng vai client)

#[tokio::main]
async fn main() {
    let frontend_addr = "127.0.0.1:18080";
    let backend_addr = "127.0.0.1:19001";

    let listener = TcpListener::bind(frontend_addr).await.unwrap();
    println!("Reverse Proxy đang nghe tại http://{}", frontend_addr);
    println!("Sẵn sàng chuyển tiếp toàn bộ lưu lượng sang {}...", backend_addr);

    loop {
        // 1. Đón khách gọi vào cổng mặt tiền 18080
        let (mut client_socket, client_addr) = listener.accept().await.unwrap();

        tokio::spawn(async move {
            // 2. Proxy chủ động mở kết nối tới server Backend (19001)
            let mut backend_socket = match TcpStream::connect(backend_addr).await {
                Ok(stream) => stream,
                Err(e) => {
                    println!("[!] Không kết nối được tới Backend {}: {}", backend_addr, e);
                    return; // Backend chết thì đóng kết nối của khách này, proxy vẫn sống
                }
            };

            // 3. Nối thông 2 đường ống: Client <-> Proxy <-> Backend
            // Hàm này tự đọc/ghi song song cả 2 chiều cho tới khi một bên ngắt kết nối
            match copy_bidirectional(&mut client_socket, &mut backend_socket).await {
                Ok((to_backend, to_client)) => {
                    println!(
                        "[{}] Đã chuyển tiếp: {} bytes lên | {} bytes về",
                        client_addr, to_backend, to_client
                    );
                }
                Err(e) => {
                    println!("[!] Lỗi truyền tải với {}: {}", client_addr, e);
                }
            }
        });
    }
}

// TcpStream::connect(...): Nếu TcpListener là người mở cửa chờ khách gõ, thì TcpStream::connect là hành động chủ động bấm số gọi đi tới một server khác.
// tokio::io::copy_bidirectional(&mut a, &mut b): Thay vì bạn phải tự viết vòng lặp read từ A rồi write_all sang B (và ngược lại từ B về A), Tokio cung cấp sẵn hàm này để bơm byte hai chiều đồng thời cực kỳ tối ưu, xong việc còn trả về chính xác tổng số byte đã đi qua mỗi chiều.

// python -m http.server 19001
// cargo run

// Sang Bước 4: Biến hình thành TCP Reverse Proxy thật sự (TcpStream & copy_bidirectional).

// Ở Bước 1–3, server của bạn tự nhận dữ liệu rồi tự xử lý. Còn Reverse Proxy đóng vai trò "trạm trung chuyển" đứng ở giữa:

// Khách (trình duyệt hoặc curl) gọi vào cổng 18080 (cổng mặt tiền của Rust).

// Rust lập tức mở một kết nối mới tới server nội bộ phía sau ở cổng 19001 (Backend).

// Rust nối thông hai đầu ống lại: khách gửi gì thì chuyển thẳng cho Backend, Backend trả gì thì đẩy ngược về cho khách.
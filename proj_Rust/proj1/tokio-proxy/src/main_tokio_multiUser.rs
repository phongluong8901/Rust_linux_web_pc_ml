use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

#[tokio::main]
async fn main() {
    let listener = TcpListener::bind("127.0.0.1:18080").await.unwrap();
    println!("Server đang nghe tại 127.0.0.1:18080 (Sẵn sàng đón nhiều khách)...");

    // 1. Vòng lặp vô tận của tổng đài: đón xong người này lại quay ra chờ người tiếp theo
    loop {
        let (mut socket, addr) = listener.accept().await.unwrap();
        println!("[+] Khách mới kết nối: {}", addr);

        // 2. Giao vị khách này cho một "nhân viên ảo" (Task) chăm sóc riêng
        tokio::spawn(async move {
            let mut buf = [0u8; 1024];

            // 3. Vòng lặp trò chuyện liên tục với riêng vị khách này
            loop {
                // Thay .unwrap() bằng `match` để xử lý 3 tình huống có thể xảy ra khi đọc mạng
                let n = match socket.read(&mut buf).await {
                    Ok(0) => {
                        // Nhận 0 byte nghĩa là khách đã chủ động đóng kết nối
                        println!("[-] Khách {} đã ngắt kết nối.", addr);
                        break; // Thoát vòng lặp của riêng khách này
                    }
                    Ok(n) => n, // Đọc thành công n byte -> gán vào biến `n`
                    Err(e) => {
                        // Khách tắt ngang terminal hoặc rớt mạng
                        println!("[!] Mất kết nối với {}: {}", addr, e);
                        break;
                    }
                };

                println!(
                    "[{}] Gửi: {}",
                    addr,
                    String::from_utf8_lossy(&buf[..n]).trim()
                );

                // Gửi phản hồi lại; nếu gửi lỗi thì cũng thoát vòng lặp
                if socket.write_all(&buf[..n]).await.is_err() {
                    break;
                }
            }
        });
    }
}


// Sang Bước 2: Đón hàng nghìn khách cùng lúc với tokio::spawn và match.

// Ở Bước 1 có 2 điểm yếu: server chỉ tiếp đúng 1 khách rồi tắt, và nếu khách ngắt mạng thì .unwrap() làm sập luôn server. Bước 2 sẽ xử lý triệt để cả hai.

// std::thread::spawn tạo OS Thread thật của Windows/Linux (mỗi thread ngốn ~2MB RAM, tạo 10.000 thread là treo máy).
// tokio::spawn tạo Async Task (green thread) do chính Tokio tự điều phối, mỗi task chỉ tốn vài trăm byte RAM -> máy bạn gánh nhẹ nhàng 100.000+ kết nối đồng thời. Từ khóa async move đẩy quyền sở hữu socket và addr vào trong task đó.

// match socket.read(...).await (Xử lý lỗi chuẩn công nghiệp):
// Thay vì dùng .unwrap() (lỗi là sập cả server), match bắt trọn 3 kịch bản:

// Ok(0): Tín hiệu chuẩn của giao thức TCP báo khách đã bấm thoát (EOF).

// Ok(n): Có n byte dữ liệu mới gửi tới.

// Err(e): Lỗi đường truyền — ta chỉ break khỏi task của khách đó, còn server và các khách khác vẫn chạy bình thường.

// Hai vòng loop lồng nhau:

// loop ngoài cùng chạy ở main: chỉ làm đúng một việc là nhận khách (accept) rồi đẩy ngay sang tokio::spawn.

// loop bên trong chạy riêng cho từng khách: chat qua lại bao nhiêu câu cũng được cho tới khi khách thoát.

// curl.exe telnet://127.0.0.1:18080
use std::net::SocketAddr; // [MỚI] Kiểu dữ liệu lưu địa chỉ IP:Port của khách
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::broadcast; // [MỚI] Channel phát thanh: 1 người gửi, tất cả người nghe đều nhận được

#[tokio::main]
async fn main() {
    let listener = TcpListener::bind("127.0.0.1:18080").await.unwrap();
    println!("Chat Server đang chạy tại 127.0.0.1:18080...");

    // [MỚI] Tạo kênh phát thanh chứa tối đa 100 tin nhắn chờ; gửi kèm (Địa chỉ người gửi, Nội dung)
    let (tx, _rx) = broadcast::channel::<(SocketAddr, String)>(100);

    loop {
        let (mut socket, addr) = listener.accept().await.unwrap();
        println!("[+] {} vừa vào phòng.", addr);

        // [MỚI] Nhân bản đầu phát `tx` và đăng ký 1 đầu nghe `rx` riêng cho vị khách này
        let tx = tx.clone();
        let mut rx = tx.subscribe();

        tokio::spawn(async move {
            let mut buf = [0u8; 1024];

            loop {
                // [MỚI] Đua song song 2 việc cùng lúc: việc nào xong trước thì chạy nhánh đó!
                tokio::select! {
                    // Nhánh 1: Khách này gõ phím gửi dữ liệu lên server
                    result = socket.read(&mut buf) => {
                        let n = match result {
                            Ok(0) | Err(_) => {
                                println!("[-] {} đã rời phòng.", addr);
                                break;
                            }
                            Ok(n) => n,
                        };

                        let msg = String::from_utf8_lossy(&buf[..n]).trim().to_string();
                        if !msg.is_empty() {
                            // Phát tin nhắn của khách này ra toàn bộ kênh
                            // [THÊM DÒNG NÀY] In ra Terminal 1 để xác nhận server đã nhận và phát lên kênh
                            println!("[Kênh chung] {} nhắn: {}", addr, msg);
                            let _ = tx.send((addr, msg));
                        }
                    }

                    // Nhánh 2: Có người khác vừa phát tin nhắn vào kênh chung
                    result = rx.recv() => {
                        if let Ok((sender_addr, msg)) = result {
                            // Chỉ gửi cho khách nếu người nhắn KHÔNG PHẢI chính họ
                            if sender_addr != addr {
                                let tin_gui_di = format!("[{}]: {}\r\n", sender_addr, msg);
                                if socket.write_all(tin_gui_di.as_bytes()).await.is_err() {
                                    break;
                                }
                            }
                        }
                    }
                }
            }
        });
    }
}

// Sang Bước 3: Phát tin nhắn cho tất cả khách với broadcast channel và tokio::select!.

// Ở Bước 2, mỗi khách chỉ tự nói chuyện với chính mình. Bây giờ ta nối các phòng lại thành một Chat Server thật sự: khách A gõ chữ, khách B và C lập tức nhận được.

// tokio::sync::broadcast & tx.subscribe():

// Khác với crossbeam ở Project 1 (1 tin nhắn chỉ 1 worker lấy mất), broadcast giống đài phát thanh: cứ gọi tx.subscribe() là tạo thêm một chiếc radio rx, hễ có tin gửi vào tx là mọi radio đều nhận được bản sao.

// tokio::select! (Đua bất đồng bộ):

// Nếu chỉ dùng .await tuần tự, task sẽ đứng kẹt ở socket.read() chờ khách gõ phím và bị "điếc" không nhận được tin nhắn từ người khác gửi tới.

// tokio::select! theo dõi cả 2 nhánh cùng một lúc: khách gõ phím thì chạy Nhánh 1, người khác nhắn tin tới thì chạy Nhánh 2.
// curl.exe telnet://127.0.0.1:18080
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use tokio::io::copy_bidirectional;
use tokio::net::{TcpListener, TcpStream};
use tokio::signal; // [MỚI] Lắng nghe tín hiệu hệ điều hành (SIGINT / Ctrl+C)

#[tokio::main]
async fn main() {
    let frontend_addr = "127.0.0.1:18080";
    let listener = TcpListener::bind(frontend_addr).await.unwrap();

    // Danh sách các server backend phía sau
    let backends = Arc::new(vec!["127.0.0.1:19001", "127.0.0.1:19002"]);
    // Bộ đếm lượt khách để chia tải xoay vòng (Round-Robin)
    let counter = Arc::new(AtomicUsize::new(0));

    println!("Load Balancer đang chạy tại http://{}", frontend_addr);
    println!("Chia tải xoay vòng giữa: {:?} (Bấm Ctrl+C để dừng)\n", backends);

    loop {
        // Đua song song giữa: "Có khách mới gọi tới" vs "Người dùng bấm Ctrl+C"
        tokio::select! {
            // Nhánh 1: Đón khách mới
            accept_res = listener.accept() => {
                let (mut client_socket, client_addr) = accept_res.unwrap();
                let backends = Arc::clone(&backends);
                let counter = Arc::clone(&counter);

                tokio::spawn(async move {
                    // Lấy số thứ tự tăng dần rồi chia lấy dư (%) để xoay vòng: 0 -> 1 -> 0 -> 1...
                    let idx = counter.fetch_add(1, Ordering::Relaxed) % backends.len();
                    let target = backends[idx];

                    let mut backend_socket = match TcpStream::connect(target).await {
                        Ok(stream) => stream,
                        Err(e) => {
                            println!("[!] Backend {} đang tắt hoặc lỗi: {}", target, e);
                            return;
                        }
                    };

                    if let Ok((up, down)) = copy_bidirectional(&mut client_socket, &mut backend_socket).await {
                        println!("[{}] -> [{}] ({}B lên | {}B về)", client_addr, target, up, down);
                    }
                });
            }

            // Nhánh 2: Bắt tín hiệu Ctrl+C từ OS
            _ = signal::ctrl_c() => {
                println!("\n[Shutdown] Đã nhận Ctrl+C từ OS. Đóng cổng và thoát an toàn!");
                break; // Thoát khỏi vòng lặp tổng đài
            }
        }
    }
}

// Sang Bước 5 (Bước cuối Project 2): Load Balancer xoay vòng + Bắt tín hiệu OS (Ctrl + C).

// Ở bước này, ta ghép luôn bộ đôi Arc + AtomicUsize bạn đã học ở Project 1 vào Tokio để chia đều khách sang 2 backend (19001 và 19002), đồng thời dùng tokio::signal::ctrl_c() để tắt server êm đẹp khi bạn bấm Ctrl + C.

// Thuật toán Round-Robin không dùng khóa (fetch_add % len): Mỗi lần có kết nối mới, counter tăng lên 1 ở cấp độ phần cứng CPU rồi chia lấy dư cho số lượng backend (2), giúp điều hướng luân phiên 19001 -> 19002 -> 19001 mà không gây nghẽn cổ chai.

// tokio::signal::ctrl_c() trong select!: Thay vì để hệ điều hành giết ngang tiến trình (có thể làm hỏng file log hoặc rò rỉ tài nguyên sau này), server chủ động bắt sự kiện Ctrl + C và thoát vòng lặp một cách có kiểm soát.

// python -m http.server 19001

// cd src
// python -m http.server 19002

// cargo run
use tokio::io::{copy_bidirectional, AsyncReadExt};
use tokio::net::TcpStream;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let relay_addr = "127.0.0.1:17000";
    let local_addr = "127.0.0.1:3000";
    println!("[Agent] Dang ket noi nguoc len Relay {relay_addr} -> tro ve {local_addr}");

    loop {
        // 1. Chủ động nối ngược lên Relay Server
        let mut relay_stream = match TcpStream::connect(relay_addr).await {
            Ok(s) => s,
            Err(_) => {
                tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                continue;
            }
        };

        // 2. Chờ Relay gửi tín hiệu "GO" khi có khách truy cập
        let mut sig = [0u8; 2];
        if relay_stream.read_exact(&mut sig).await.is_err() || &sig != b"GO" {
            continue;
        }

        // 3. Mở kết nối vào web app nội bộ (localhost:3000) và bơm dữ liệu 2 chiều ở nền
        tokio::spawn(async move {
            match TcpStream::connect(local_addr).await {
                Ok(mut local_stream) => {
                    let _ = copy_bidirectional(&mut relay_stream, &mut local_stream).await;
                }
                Err(e) => println!("[Agent] Khong noi duoc vao Local App ({local_addr}): {e}"),
            }
        });
    }
}
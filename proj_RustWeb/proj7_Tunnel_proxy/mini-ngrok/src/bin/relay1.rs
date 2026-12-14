use tokio::io::{copy_bidirectional, AsyncWriteExt};
use tokio::net::TcpListener;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let tunnel_listener = TcpListener::bind("127.0.0.1:17000").await?; // Cổng đón Agent
    let public_listener = TcpListener::bind("127.0.0.1:18080").await?; // Cổng công khai cho trình duyệt

    println!("[Relay] Cong Tunnel (cho Agent): 127.0.0.1:17000");
    println!("[Relay] Cong Public (cho Khach): http://127.0.0.1:18080");

    loop {
        // 1. Chờ Agent mở sẵn 1 đường hầm dự phòng
        let (mut agent_stream, agent_addr) = tunnel_listener.accept().await?;
        println!("[Relay] Agent {agent_addr} da san sang trong ham.");

        // 2. Chờ khách (trình duyệt / curl) gọi vào cổng 18080
        let (mut public_stream, pub_addr) = public_listener.accept().await?;
        println!("[Relay] Khach {pub_addr} truy cap -> kich hoat duong ham!");

        // 3. Gửi tín hiệu "GO" báo Agent nối vào localhost:3000 rồi bơm dữ liệu 2 chiều
        tokio::spawn(async move {
            if agent_stream.write_all(b"GO").await.is_err() {
                return;
            }
            match copy_bidirectional(&mut public_stream, &mut agent_stream).await {
                Ok((up, down)) => println!("[Relay] Dong ham: Gui {up}B / Nhan {down}B"),
                Err(e) => println!("[Relay] Loi duong ham: {e}"),
            }
        });
    }
}
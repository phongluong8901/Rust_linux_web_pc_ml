use futures::StreamExt;
use tokio::io::copy_bidirectional;
use tokio::net::TcpStream;
use tokio_util::compat::{FuturesAsyncReadCompatExt, TokioAsyncReadCompatExt}; // [M] Chuyển đổi qua lại giữa Tokio <-> Futures

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let relay_addr = "127.0.0.1:17000";
    let local_addr = "127.0.0.1:3000";
    println!("[Agent] Dang ket noi Yamux len Relay {relay_addr} -> tro ve {local_addr}");

    loop {
        // 1. Mở DUY NHẤT 1 kết nối TCP lên Relay
        let relay_stream = match TcpStream::connect(relay_addr).await {
            Ok(s) => {
                println!("[Agent] Da thong duong ham Yamux toi Relay!");
                s
            }
            Err(_) => {
                tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                continue;
            }
        };

        // [M] Bọc kết nối TCP vào Yamux (chế độ Client)
        let conn = yamux::Connection::new(
            relay_stream.compat(),
            yamux::Config::default(),
            yamux::Mode::Client,
        );

        // [M] Nhận lần lượt từng luồng ảo do Relay mở sang
        let mut incoming = Box::pin(yamux::into_stream(conn));
        while let Some(res) = incoming.next().await {
            match res {
                Ok(yamux_stream) => {
                    tokio::spawn(async move {
                        let mut tunnel_stream = yamux_stream.compat();
                        match TcpStream::connect(local_addr).await {
                            Ok(mut local_stream) => {
                                let _ = copy_bidirectional(&mut tunnel_stream, &mut local_stream).await;
                            }
                            Err(e) => println!("[Agent] Loi ket noi Local App: {e}"),
                        }
                    });
                }
                Err(e) => {
                    println!("[Agent] Mat ket noi Yamux ({e}), dang thu noi lai...");
                    break;
                }
            }
        }

        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    }
}
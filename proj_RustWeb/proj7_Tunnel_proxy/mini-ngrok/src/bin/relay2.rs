use futures::StreamExt;
use std::sync::Arc;
use tokio::io::copy_bidirectional;
use tokio::net::TcpListener;
use tokio::sync::RwLock;
use tokio_util::compat::{FuturesAsyncReadCompatExt, TokioAsyncReadCompatExt}; // [M] Chuyển đổi qua lại giữa Tokio <-> Futures

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let tunnel_listener = TcpListener::bind("127.0.0.1:17000").await?;
    let public_listener = TcpListener::bind("127.0.0.1:18080").await?;

    println!("[Relay] Cong Tunnel (Yamux): 127.0.0.1:17000");
    println!("[Relay] Cong Public (Khach): http://127.0.0.1:18080");

    // [M] Lưu bộ điều khiển Yamux của Agent hiện tại để chia sẻ cho mọi request khách
    let agent_ctrl: Arc<RwLock<Option<yamux::Control>>> = Arc::new(RwLock::new(None));

    // [M] Task nền: luôn chờ Agent kết nối (hoặc kết nối lại nếu Agent bị tắt/mở lại)
    let ctrl_for_tunnel = Arc::clone(&agent_ctrl);
    tokio::spawn(async move {
        loop {
            if let Ok((agent_stream, addr)) = tunnel_listener.accept().await {
                println!("[Relay] Agent {addr} da ket noi -> khoi tao duong ham Yamux!");

                // [M] Bọc TcpStream trong Yamux Connection (chế độ Server)
                let mut conn = yamux::Connection::new(
                    agent_stream.compat(),
                    yamux::Config::default(),
                    yamux::Mode::Server,
                );

                // [M] Lấy tay cầm Control để mở các luồng ảo (open_stream)
                let ctrl = conn.control();
                *ctrl_for_tunnel.write().await = Some(ctrl);

                // [M] Chạy vòng lặp nền nuôi sống kết nối Yamux cho đến khi Agent ngắt
                tokio::spawn(async move {
                    yamux::into_stream(conn)
                        .for_each(|_| futures::future::ready(()))
                        .await;
                    println!("[Relay] Agent {addr} da ngat duong ham Yamux.");
                });
            }
        }
    });

    // Vòng lặp chính: đón mọi khách truy cập vào cổng 18080
    loop {
        let (mut public_stream, pub_addr) = public_listener.accept().await?;
        let ctrl_opt = agent_ctrl.read().await.clone();

        tokio::spawn(async move {
            let Some(mut ctrl) = ctrl_opt else {
                println!("[Relay] Khach {pub_addr} bi tu choi (chua co Agent ket noi).");
                return;
            };

            // [M] Mở 1 luồng ảo mới bên trong đường hầm TCP duy nhất
            match ctrl.open_stream().await {
                Ok(yamux_stream) => {
                    let mut tunnel_stream = yamux_stream.compat(); // [M] Đổi sang Tokio AsyncRead/Write
                    match copy_bidirectional(&mut public_stream, &mut tunnel_stream).await {
                        Ok((up, down)) => {
                            println!("[Relay] Luong ao cho {pub_addr} xong: Gui {up}B / Nhan {down}B");
                        }
                        Err(e) => println!("[Relay] Loi luong ao: {e}"),
                    }
                }
                Err(e) => println!("[Relay] Khong mo duoc luong ao Yamux: {e}"),
            }
        });
    }
}
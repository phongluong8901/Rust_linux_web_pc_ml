use futures::StreamExt;
use std::sync::Arc;
use tokio::io::copy_bidirectional;
use tokio::net::TcpListener;
use tokio::sync::RwLock;
use tokio_rustls::rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer}; // [M] Kiểu khóa bí mật cho rustls
use tokio_rustls::rustls::ServerConfig;                                    // [M] Cấu hình TLS Server
use tokio_rustls::TlsAcceptor;                                             // [M] Bộ bắt tay TLS phía Relay
use tokio_util::compat::{FuturesAsyncReadCompatExt, TokioAsyncReadCompatExt};

fn build_tls_acceptor() -> Result<TlsAcceptor, Box<dyn std::error::Error>> { // [M] Tự sinh cert cho "localhost" & lưu cert.pem
    let certified = rcgen::generate_simple_self_signed(vec!["localhost".to_string()])?;
    std::fs::write("cert.pem", certified.cert.pem())?; // [M] Xuất cert.pem để Agent đọc và tin cậy

    let cert_der = certified.cert.der().clone();
    let key_der = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(
        certified.key_pair.serialize_der(),
    ));

    let config = ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(vec![cert_der], key_der)?;

    Ok(TlsAcceptor::from(Arc::new(config)))
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let tls_acceptor = build_tls_acceptor()?; // [M] Khởi tạo TLS Acceptor khi bật Relay
    let tunnel_listener = TcpListener::bind("127.0.0.1:17000").await?;
    let public_listener = TcpListener::bind("127.0.0.1:18080").await?;

    println!("[Relay] Da sinh cert.pem -> Cong Tunnel (TLS + Yamux): 127.0.0.1:17000");
    println!("[Relay] Cong Public (Khach): http://127.0.0.1:18080");

    let agent_ctrl: Arc<RwLock<Option<yamux::Control>>> = Arc::new(RwLock::new(None));

    let ctrl_for_tunnel = Arc::clone(&agent_ctrl);
    tokio::spawn(async move {
        loop {
            if let Ok((agent_stream, addr)) = tunnel_listener.accept().await {
                let acceptor = tls_acceptor.clone();
                let ctrl_slot = Arc::clone(&ctrl_for_tunnel);

                tokio::spawn(async move {
                    // [M] Bắt tay TLS trước khi mở Yamux
                    let tls_stream = match acceptor.accept(agent_stream).await {
                        Ok(s) => s,
                        Err(e) => {
                            println!("[Relay] Loi bat tay TLS voi {addr}: {e}");
                            return;
                        }
                    };

                    println!("[Relay] Agent {addr} da thong duong ham TLS + Yamux!");

                    // [M] Bọc tls_stream (thay vì tcp thô) vào Yamux
                    let mut conn = yamux::Connection::new(
                        tls_stream.compat(),
                        yamux::Config::default(),
                        yamux::Mode::Server,
                    );

                    let ctrl = conn.control();
                    *ctrl_slot.write().await = Some(ctrl);

                    yamux::into_stream(conn)
                        .for_each(|_| futures::future::ready(()))
                        .await;
                    println!("[Relay] Agent {addr} da ngat duong ham TLS + Yamux.");
                });
            }
        }
    });

    loop {
        let (mut public_stream, pub_addr) = public_listener.accept().await?;
        let ctrl_opt = agent_ctrl.read().await.clone();

        tokio::spawn(async move {
            let Some(mut ctrl) = ctrl_opt else {
                println!("[Relay] Khach {pub_addr} bi tu choi (chua co Agent ket noi).");
                return;
            };

            match ctrl.open_stream().await {
                Ok(yamux_stream) => {
                    let mut tunnel_stream = yamux_stream.compat();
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
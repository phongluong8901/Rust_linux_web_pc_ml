use futures::StreamExt;
use std::io::BufReader;
use std::sync::Arc;
use tokio::io::copy_bidirectional;
use tokio::net::TcpStream;
use tokio_rustls::rustls::pki_types::ServerName;               // [M] Tên miền SNI để xác thực chứng chỉ
use tokio_rustls::rustls::{ClientConfig, RootCertStore};       // [M] Kho chứng chỉ tin cậy phía Agent
use tokio_rustls::TlsConnector;                                // [M] Bộ bắt tay TLS phía Client
use tokio_util::compat::{FuturesAsyncReadCompatExt, TokioAsyncReadCompatExt};

fn build_tls_connector() -> Result<TlsConnector, Box<dyn std::error::Error>> { // [M] Nạp cert.pem do Relay sinh ra
    let cert_file = std::fs::File::open("cert.pem")?;
    let mut reader = BufReader::new(cert_file);

    let mut root_store = RootCertStore::empty();
    for cert in rustls_pemfile::certs(&mut reader) {
        root_store.add(cert?)?;
    }

    let config = ClientConfig::builder()
        .with_root_certificates(root_store)
        .with_no_client_auth();

    Ok(TlsConnector::from(Arc::new(config)))
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let relay_addr = "127.0.0.1:17000";
    let local_addr = "127.0.0.1:3000";
    let tls_connector = build_tls_connector()?; // [M] Tạo TLS Connector (nhớ chạy relay trước để có cert.pem)

    println!("[Agent] Dang ket noi TLS + Yamux len Relay {relay_addr} -> tro ve {local_addr}");

    loop {
        let tcp_stream = match TcpStream::connect(relay_addr).await {
            Ok(s) => s,
            Err(_) => {
                tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                continue;
            }
        };

        // [M] Nâng cấp kết nối TCP lên TLS (xác thực chứng chỉ "localhost")
        let domain = ServerName::try_from("localhost")?;
        let tls_stream = match tls_connector.connect(domain, tcp_stream).await {
            Ok(s) => {
                println!("[Agent] Da thong duong ham TLS + Yamux toi Relay!");
                s
            }
            Err(e) => {
                println!("[Agent] Loi bat tay TLS ({e}), thu lai sau 1s...");
                tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                continue;
            }
        };

        // [M] Bọc tls_stream vào Yamux
        let conn = yamux::Connection::new(
            tls_stream.compat(),
            yamux::Config::default(),
            yamux::Mode::Client,
        );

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
                    println!("[Agent] Mat ket noi TLS + Yamux ({e}), dang thu noi lai...");
                    break;
                }
            }
        }

        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    }
}
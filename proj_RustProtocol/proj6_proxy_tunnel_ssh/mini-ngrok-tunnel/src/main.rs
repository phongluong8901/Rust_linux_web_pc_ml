// Sang Bước 3 (bước cuối của mini-ngrok-tunnel): bọc toàn bộ đường hầm điều khiển & Yamux bằng TLS 1.3 (tokio-rustls + rcgen).
// Server tự sinh chứng chỉ tự ký cho localhost và xuất ra file tunnel_cert.der; Agent nạp đúng chứng chỉ đó vào RootCertStore (Certificate Pinning) để mã hóa toàn bộ lưu lượng đi qua đường hầm.

use futures::future::poll_fn;
use rustls_pki_types::{CertificateDer, PrivateKeyDer, ServerName}; // [M] Kiểu dữ liệu chứng chỉ & tên miền TLS
use std::env;
use std::error::Error;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{self, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt}; // [M] Thêm AsyncRead/AsyncWrite cho hàm auth generic
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, oneshot, RwLock};
use tokio_rustls::rustls::{ClientConfig, RootCertStore, ServerConfig}; // [M] Cấu hình TLS Server/Client
use tokio_rustls::{TlsAcceptor, TlsConnector}; // [M] Bộ bọc luồng TCP -> TLS bất đồng bộ
use tokio_util::compat::{FuturesAsyncReadCompatExt, TokioAsyncReadCompatExt};
use yamux::{Config, Connection, Mode};

type StreamRequester = mpsc::Sender<oneshot::Sender<Result<yamux::Stream, yamux::ConnectionError>>>;

const DEFAULT_TOKEN: &str = "secret-tunnel-2026";
const CERT_FILE: &str = "tunnel_cert.der"; // [M] File chứng chỉ dùng chung để Agent xác minh Server
const AUTH_OK: u8 = 0x01;
const AUTH_ERR: u8 = 0x00;

// [M] Đổi sang generic AsyncRead + AsyncWrite để chạy trực tiếp bên trong kênh mã hóa TLS
async fn verify_agent_token<S>(stream: &mut S, expected: &str) -> io::Result<bool>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let len = stream.read_u16().await? as usize;
    if len > 256 {
        stream.write_u8(AUTH_ERR).await?;
        return Ok(false);
    }
    let mut buf = vec![0u8; len];
    stream.read_exact(&mut buf).await?;
    let ok = buf == expected.as_bytes();
    stream.write_u8(if ok { AUTH_OK } else { AUTH_ERR }).await?;
    stream.flush().await?;
    Ok(ok)
}

// [M] Đổi sang generic AsyncRead + AsyncWrite để gửi Token qua kênh mã hóa TLS
async fn send_agent_token<S>(stream: &mut S, token: &str) -> io::Result<bool>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let bytes = token.as_bytes();
    stream.write_u16(bytes.len() as u16).await?;
    stream.write_all(bytes).await?;
    stream.flush().await?;
    let resp = stream.read_u8().await?;
    Ok(resp == AUTH_OK)
}

// [M] Sinh cặp khóa + chứng chỉ tự ký cho "localhost", lưu cert ra đĩa để Agent tin cậy
fn build_tls_acceptor() -> Result<TlsAcceptor, Box<dyn Error>> {
    let certified = rcgen::generate_simple_self_signed(vec!["localhost".to_string()])?;
    let cert_der = certified.cert.der().clone();
    let key_der = PrivateKeyDer::try_from(certified.key_pair.serialize_der())
        .map_err(|e| format!("Loi tao PrivateKeyDer: {e}"))?;

    std::fs::write(CERT_FILE, cert_der.as_ref())?;
    let cfg = ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(vec![cert_der], key_der)?;
    Ok(TlsAcceptor::from(Arc::new(cfg)))
}

// [M] Nạp file chứng chỉ của Server vào RootCertStore để Agent kết nối TLS an toàn
fn build_tls_connector() -> Result<TlsConnector, Box<dyn Error>> {
    let cert_bytes = std::fs::read(CERT_FILE)
        .map_err(|_| format!("Khong tim thay '{CERT_FILE}'! Hay khoi dong Tunnel Server truoc."))?;
    let mut roots = RootCertStore::empty();
    roots.add(CertificateDer::from(cert_bytes))?;
    let cfg = ClientConfig::builder()
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(TlsConnector::from(Arc::new(cfg)))
}

// =========================================================================
// 1. TUNNEL SERVER (TLS + Token Auth + Yamux)
// =========================================================================
async fn run_server(
    control_addr: SocketAddr,
    public_addr: SocketAddr,
    expected_token: String,
) -> Result<(), Box<dyn Error>> {
    let tls_acceptor = build_tls_acceptor()?; // [M] Khởi tạo TLS Acceptor
    let control_listener = TcpListener::bind(control_addr).await?;
    let public_listener = TcpListener::bind(public_addr).await?;

    let active_agent: Arc<RwLock<Option<StreamRequester>>> = Arc::new(RwLock::new(None));

    println!("[TUNNEL SERVER | TLS] Cong dieu khien (Agent) : {control_addr}");
    println!("[TUNNEL SERVER | TLS] Cong cong khai (Public) : {public_addr}");
    println!("[TUNNEL SERVER | TLS] Auth Token              : {expected_token}");
    println!("[TUNNEL SERVER | TLS] Da xuat chung chi       : {CERT_FILE}\n");

    let agent_slot = Arc::clone(&active_agent);
    tokio::spawn(async move {
        loop {
            let Ok((tcp_stream, peer)) = control_listener.accept().await else {
                continue;
            };

            // [M] Bắt tay TLS trước khi đọc Token hay khởi tạo Yamux
            let mut tls_stream = match tls_acceptor.accept(tcp_stream).await {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("[SERVER TLS ERR] Bat tay TLS that bai voi {peer}: {e}");
                    continue;
                }
            };

            // Xác thực Token bên trong kênh đã mã hóa TLS
            match verify_agent_token(&mut tls_stream, &expected_token).await {
                Ok(true) => println!("[SERVER] Agent {peer} xac thuc TLS + Token THANH CONG!"),
                Ok(false) => {
                    eprintln!("[SERVER WARN] Tu choi Agent {peer}: Sai Token!");
                    continue;
                }
                Err(e) => {
                    eprintln!("[SERVER ERR] Loi handshake voi {peer}: {e}");
                    continue;
                }
            }

            // [M] Chạy Yamux trực tiếp trên TlsStream (toàn bộ stream con đều được mã hóa TLS)
            let mut conn = Connection::new(tls_stream.compat(), Config::default(), Mode::Server);
            let (req_tx, mut req_rx) =
                mpsc::channel::<oneshot::Sender<Result<yamux::Stream, yamux::ConnectionError>>>(64);

            *agent_slot.write().await = Some(req_tx);

            let slot_cleanup = Arc::clone(&agent_slot);
            tokio::spawn(async move {
                loop {
                    tokio::select! {
                        Some(reply_tx) = req_rx.recv() => {
                            let res = poll_fn(|cx| conn.poll_new_outbound(cx)).await;
                            let is_err = res.is_err();
                            let _ = reply_tx.send(res);
                            if is_err {
                                break;
                            }
                        }
                        inbound = poll_fn(|cx| conn.poll_next_inbound(cx)) => {
                            match inbound {
                                Some(Ok(_)) => {}
                                Some(Err(e)) => {
                                    eprintln!("[SERVER] Ket noi Yamux/TLS voi Agent bi gian doan: {e}");
                                    break;
                                }
                                None => {
                                    println!("[SERVER] Local Agent {peer} da ngat ket noi.");
                                    break;
                                }
                            }
                        }
                    }
                }
                *slot_cleanup.write().await = None;
            });
        }
    });

    loop {
        let (mut user_stream, user_peer) = public_listener.accept().await?;
        let agent_ref = Arc::clone(&active_agent);

        tokio::spawn(async move {
            let maybe_tx = agent_ref.read().await.clone();
            let Some(req_tx) = maybe_tx else {
                let _ = user_stream
                    .write_all(b"HTTP/1.1 503 Service Unavailable\r\n\r\nChua co Local Agent ket noi!\n")
                    .await;
                return;
            };

            let (reply_tx, reply_rx) = oneshot::channel();
            if req_tx.send(reply_tx).await.is_err() {
                return;
            }

            match reply_rx.await {
                Ok(Ok(yamux_stream)) => {
                    println!("[PUBLIC -> TLS TUNNEL] {user_peer} da duoc ghep vao Yamux stream");
                    let mut tunnel_io = yamux_stream.compat();
                    match io::copy_bidirectional(&mut user_stream, &mut tunnel_io).await {
                        Ok((up, down)) => println!(
                            "[CLOSED] {user_peer} | User->Local: {up} B | Local->User: {down} B"
                        ),
                        Err(e) => eprintln!("[RELAY ERR] {user_peer}: {e}"),
                    }
                }
                _ => {
                    eprintln!("[SERVER ERR] Khong the mo Yamux stream cho {user_peer}");
                }
            }
        });
    }
}

// =========================================================================
// 2. LOCAL AGENT (TLS + Token Auth + Auto-Reconnect)
// =========================================================================
async fn run_agent_session(
    server_addr: SocketAddr,
    local_target: SocketAddr,
    token: &str,
) -> Result<bool, Box<dyn Error>> {
    let connector = build_tls_connector()?; // [M] Nạp chứng chỉ tin cậy mỗi lần nối lại
    println!("[LOCAL AGENT] Dang ket noi TLS toi Tunnel Server {server_addr}...");
    let tcp_stream = TcpStream::connect(server_addr).await?;

    // [M] Nâng cấp TCP lên TLS với tên miền "localhost" khớp chứng chỉ tự ký
    let domain = ServerName::try_from("localhost")?;
    let mut tls_stream = connector.connect(domain, tcp_stream).await?;

    if !send_agent_token(&mut tls_stream, token).await? {
        eprintln!("[LOCAL AGENT] BI TU CHOI: Sai Auth Token! Dung ket noi.");
        return Ok(false);
    }

    println!("[LOCAL AGENT] TLS + Token OK! Da thiet lap duong ham ma hoa -> {local_target}\n");
    let mut conn = Connection::new(tls_stream.compat(), Config::default(), Mode::Client);

    while let Some(res) = poll_fn(|cx| conn.poll_next_inbound(cx)).await {
        let yamux_stream = res?;
        tokio::spawn(async move {
            println!("[AGENT <- TLS TUNNEL] Nhan luong moi -> ket noi dich vu local {local_target}");
            match TcpStream::connect(local_target).await {
                Ok(mut local_stream) => {
                    let mut tunnel_io = yamux_stream.compat();
                    if let Err(e) = io::copy_bidirectional(&mut tunnel_io, &mut local_stream).await {
                        eprintln!("[AGENT RELAY ERR] {e}");
                    }
                }
                Err(e) => {
                    eprintln!("[AGENT ERR] Khong the ket noi dich vu local {local_target}: {e}");
                }
            }
        });
    }

    println!("[LOCAL AGENT] Duong ham TLS bi dong.");
    Ok(true)
}

async fn run_agent(server_addr: SocketAddr, local_target: SocketAddr, token: String) {
    let mut backoff_secs = 1_u64;

    loop {
        let start = std::time::Instant::now();
        match run_agent_session(server_addr, local_target, &token).await {
            Ok(false) => break,
            Ok(true) => {}
            Err(e) => eprintln!("[LOCAL AGENT ERR] {e}"),
        }

        if start.elapsed() > Duration::from_secs(10) {
            backoff_secs = 1;
        }

        println!("[AUTO-RECONNECT] Thu ket noi lai sau {backoff_secs} giay...");
        tokio::time::sleep(Duration::from_secs(backoff_secs)).await;
        backoff_secs = (backoff_secs * 2).min(10);
    }
}

// =========================================================================
// 3. DEMO WEB SERVER NỘI BỘ
// =========================================================================
async fn run_demo_web(addr: SocketAddr) -> Result<(), Box<dyn Error>> {
    let listener = TcpListener::bind(addr).await?;
    println!("[DEMO LOCAL WEB] Dang chay tai http://{addr}");

    loop {
        let (mut stream, _) = listener.accept().await?;
        tokio::spawn(async move {
            let mut buf = [0u8; 1024];
            let _ = stream.read(&mut buf).await;
            let body = "Xin chao tu dich vu Local nam sau NAT (qua mini-ngrok-tunnel TLS)!\n";
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(resp.as_bytes()).await;
        });
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    // [M] Cài đặt CryptoProvider (ring) mặc định cho rustls
    let _ = tokio_rustls::rustls::crypto::ring::default_provider().install_default();

    let args: Vec<String> = env::args().skip(1).collect();
    let mode = args.first().map(String::as_str).unwrap_or("help");

    match mode {
        "server" => {
            let ctrl: SocketAddr = args.get(1).map(String::as_str).unwrap_or("127.0.0.1:17000").parse()?;
            let pub_addr: SocketAddr = args.get(2).map(String::as_str).unwrap_or("127.0.0.1:18080").parse()?;
            let token = args.get(3).cloned().unwrap_or_else(|| DEFAULT_TOKEN.to_string());
            run_server(ctrl, pub_addr, token).await?;
        }
        "agent" => {
            let srv: SocketAddr = args.get(1).map(String::as_str).unwrap_or("127.0.0.1:17000").parse()?;
            let local: SocketAddr = args.get(2).map(String::as_str).unwrap_or("127.0.0.1:8000").parse()?;
            let token = args.get(3).cloned().unwrap_or_else(|| DEFAULT_TOKEN.to_string());
            run_agent(srv, local, token).await;
        }
        "demo-web" => {
            let addr: SocketAddr = args.get(1).map(String::as_str).unwrap_or("127.0.0.1:8000").parse()?;
            run_demo_web(addr).await?;
        }
        _ => {
            println!("Cach dung:");
            println!("  1) Dich vu Local : cargo run -- demo-web [127.0.0.1:8000]");
            println!("  2) Tunnel Server : cargo run -- server [127.0.0.1:17000] [127.0.0.1:18080] [token]");
            println!("  3) Local Agent   : cargo run -- agent [127.0.0.1:17000] [127.0.0.1:8000] [token]");
        }
    }

    Ok(())
}

// 3. Chạy và kiểm tra đường hầm mã hóa TLS
// Terminal 1 (Demo Web Local): cargo run -- demo-web
// Terminal 2 (Tunnel Server — tự sinh tunnel_cert.der): cargo run -- server
// Terminal 3 (Local Agent — tự đọc tunnel_cert.der và nối TLS): cargo run -- agent
// Terminal 4 (Người dùng bên ngoài gọi vào cổng 18080):
// curl.exe http://127.0.0.1:18080

// Sang Bước 2 của mini-ngrok-tunnel: bổ sung Token Authentication (bắt tay xác thực trước khi mở phiên Yamux để chặn người lạ chiếm đường hầm) và Auto-Reconnect (Agent tự động nối lại theo cơ chế backoff khi rớt mạng hoặc Server khởi động lại).

use futures::future::poll_fn;
use std::env;
use std::error::Error;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration; // [M] Dùng cho độ trễ Auto-Reconnect
use tokio::io::{self, AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, oneshot, RwLock};
use tokio_util::compat::{FuturesAsyncReadCompatExt, TokioAsyncReadCompatExt};
use yamux::{Config, Connection, Mode};

type StreamRequester = mpsc::Sender<oneshot::Sender<Result<yamux::Stream, yamux::ConnectionError>>>;

const DEFAULT_TOKEN: &str = "secret-tunnel-2026"; // [M] Token mặc định nếu không truyền qua CLI
const AUTH_OK: u8 = 0x01; // [M] Mã phản hồi xác thực thành công
const AUTH_ERR: u8 = 0x00; // [M] Mã phản hồi sai Token

// [M] Phía Server: đọc khung [2-byte len][token] từ Agent trước khi nâng cấp lên Yamux
async fn verify_agent_token(stream: &mut TcpStream, expected: &str) -> io::Result<bool> { // [M]
    let len = stream.read_u16().await? as usize; // [M]
    if len > 256 { // [M] Chặn gói tin quá lớn bất thường
        stream.write_u8(AUTH_ERR).await?; // [M]
        return Ok(false); // [M]
    } // [M]
    let mut buf = vec![0u8; len]; // [M]
    stream.read_exact(&mut buf).await?; // [M]
    let ok = buf == expected.as_bytes(); // [M]
    stream.write_u8(if ok { AUTH_OK } else { AUTH_ERR }).await?; // [M]
    stream.flush().await?; // [M]
    Ok(ok) // [M]
} // [M]

// [M] Phía Agent: gửi Token và chờ 1 byte kết quả từ Server
async fn send_agent_token(stream: &mut TcpStream, token: &str) -> io::Result<bool> { // [M]
    let bytes = token.as_bytes(); // [M]
    stream.write_u16(bytes.len() as u16).await?; // [M]
    stream.write_all(bytes).await?; // [M]
    stream.flush().await?; // [M]
    let resp = stream.read_u8().await?; // [M]
    Ok(resp == AUTH_OK) // [M]
} // [M]

// =========================================================================
// 1. TUNNEL SERVER (Chạy trên VPS có IP công khai)
// =========================================================================
async fn run_server(
    control_addr: SocketAddr,
    public_addr: SocketAddr,
    expected_token: String, // [M] Token bắt buộc để Agent đăng ký đường hầm
) -> Result<(), Box<dyn Error>> {
    let control_listener = TcpListener::bind(control_addr).await?;
    let public_listener = TcpListener::bind(public_addr).await?;

    let active_agent: Arc<RwLock<Option<StreamRequester>>> = Arc::new(RwLock::new(None));

    println!("[TUNNEL SERVER] Cong dieu khien (Agent) : {control_addr}");
    println!("[TUNNEL SERVER] Cong cong khai (Public) : {public_addr}");
    println!("[TUNNEL SERVER] Auth Token              : {expected_token}"); // [M]
    println!("[TUNNEL SERVER] Dang cho Local Agent ket noi vao...\n");

    let agent_slot = Arc::clone(&active_agent);
    tokio::spawn(async move {
        loop {
            let Ok((mut tcp_stream, peer)) = control_listener.accept().await else {
                continue;
            };

            // [M] Xác thực Token trước khi cho phép thiết lập Yamux
            match verify_agent_token(&mut tcp_stream, &expected_token).await { // [M]
                Ok(true) => println!("[SERVER] Agent {peer} xac thuc Token THANH CONG!"), // [M]
                Ok(false) => { // [M]
                    eprintln!("[SERVER WARN] Tu choi Agent {peer}: Sai Token!"); // [M]
                    continue; // [M]
                } // [M]
                Err(e) => { // [M]
                    eprintln!("[SERVER ERR] Loi handshake voi {peer}: {e}"); // [M]
                    continue; // [M]
                } // [M]
            } // [M]

            let mut conn = Connection::new(tcp_stream.compat(), Config::default(), Mode::Server);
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
                                    eprintln!("[SERVER] Ket noi Yamux voi Agent bi gian doan: {e}");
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
                    println!("[PUBLIC -> TUNNEL] {user_peer} da duoc ghep vao Yamux stream");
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
// 2. LOCAL AGENT (Có xác thực Token & tự động kết nối lại khi rớt mạng)
// =========================================================================
// [M] Chạy 1 phiên kết nối duy nhất; trả về Ok(false) nếu bị từ chối Token (dừng luôn, không retry)
async fn run_agent_session( // [M]
    server_addr: SocketAddr,
    local_target: SocketAddr,
    token: &str,
) -> Result<bool, Box<dyn Error>> {
    println!("[LOCAL AGENT] Dang ket noi toi Tunnel Server {server_addr}...");
    let mut tcp_stream = TcpStream::connect(server_addr).await?;

    // [M] Gửi Token xác thực trước khi khởi tạo Yamux
    if !send_agent_token(&mut tcp_stream, token).await? { // [M]
        eprintln!("[LOCAL AGENT] BI TU CHOI: Sai Auth Token! Dung ket noi."); // [M]
        return Ok(false); // [M]
    } // [M]

    println!("[LOCAL AGENT] Xac thuc OK! Da thiet lap duong ham -> {local_target}\n");
    let mut conn = Connection::new(tcp_stream.compat(), Config::default(), Mode::Client);

    while let Some(res) = poll_fn(|cx| conn.poll_next_inbound(cx)).await {
        let yamux_stream = res?;
        tokio::spawn(async move {
            println!("[AGENT <- TUNNEL] Nhan luong moi -> ket noi toi dich vu local {local_target}");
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

    println!("[LOCAL AGENT] Duong ham bi dong.");
    Ok(true) // [M] Cho phép vòng lặp ngoài tự động kết nối lại
}

// [M] Vòng lặp Auto-Reconnect với Exponential Backoff (1s -> 2s -> 4s -> tối đa 10s)
async fn run_agent(server_addr: SocketAddr, local_target: SocketAddr, token: String) { // [M]
    let mut backoff_secs = 1_u64; // [M]

    loop { // [M]
        let start = std::time::Instant::now(); // [M]
        match run_agent_session(server_addr, local_target, &token).await { // [M]
            Ok(false) => break, // [M] Sai Token -> thoát ngay, không retry vô ích
            Ok(true) => {} // [M] Rớt kết nối bình thường -> nối lại
            Err(e) => eprintln!("[LOCAL AGENT ERR] {e}"), // [M]
        } // [M]

        // [M] Nếu phiên trước sống lâu hơn 10 giây -> reset backoff về 1 giây
        if start.elapsed() > Duration::from_secs(10) { // [M]
            backoff_secs = 1; // [M]
        } // [M]

        println!("[AUTO-RECONNECT] Thu ket noi lai sau {backoff_secs} giay..."); // [M]
        tokio::time::sleep(Duration::from_secs(backoff_secs)).await; // [M]
        backoff_secs = (backoff_secs * 2).min(10); // [M]
    } // [M]
} // [M]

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
            let body = "Xin chao tu dich vu Local nam sau NAT (qua mini-ngrok-tunnel)!\n";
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
    let args: Vec<String> = env::args().skip(1).collect();
    let mode = args.first().map(String::as_str).unwrap_or("help");

    match mode {
        "server" => {
            let ctrl: SocketAddr = args.get(1).map(String::as_str).unwrap_or("127.0.0.1:17000").parse()?;
            let pub_addr: SocketAddr = args.get(2).map(String::as_str).unwrap_or("127.0.0.1:18080").parse()?;
            let token = args.get(3).cloned().unwrap_or_else(|| DEFAULT_TOKEN.to_string()); // [M]
            run_server(ctrl, pub_addr, token).await?;
        }
        "agent" => {
            let srv: SocketAddr = args.get(1).map(String::as_str).unwrap_or("127.0.0.1:17000").parse()?;
            let local: SocketAddr = args.get(2).map(String::as_str).unwrap_or("127.0.0.1:8000").parse()?;
            let token = args.get(3).cloned().unwrap_or_else(|| DEFAULT_TOKEN.to_string()); // [M]
            run_agent(srv, local, token).await;
        }
        "demo-web" => {
            let addr: SocketAddr = args.get(1).map(String::as_str).unwrap_or("127.0.0.1:8000").parse()?;
            run_demo_web(addr).await?;
        }
        _ => {
            println!("Cach dung:");
            println!("  1) Dich vu Local : cargo run -- demo-web [127.0.0.1:8000]");
            println!("  2) Tunnel Server : cargo run -- server [127.0.0.1:17000] [127.0.0.1:18080] [token]"); // [M]
            println!("  3) Local Agent   : cargo run -- agent [127.0.0.1:17000] [127.0.0.1:8000] [token]"); // [M]
        }
    }

    Ok(())
}

// 2. Chạy và kiểm tra Token Auth & Auto-Reconnect
// Terminal 1 (Demo Web Local): cargo run -- demo-web
// Terminal 2 (Tunnel Server với token my-secret):
// cargo run -- server 127.0.0.1:17000 127.0.0.1:18080 my-secret
// Terminal 3 (Test sai token rồi đúng token):
// # 1. Sai token -> bị từ chối và dừng ngay
// cargo run -- agent 127.0.0.1:17000 127.0.0.1:8000 sai-token

// # 2. Đúng token -> thiết lập đường hầm
// cargo run -- agent 127.0.0.1:17000 127.0.0.1:8000 my-secret
// Test Auto-Reconnect: Nhấn Ctrl + C tắt Terminal 2 (Server) → quan sát Terminal 3 (Agent) tự đếm ngược 1s -> 2s -> 4s... để nối lại. Bật lại Terminal 2 là đường hầm tự thông ngay lập tức!

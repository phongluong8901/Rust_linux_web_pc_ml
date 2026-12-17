use futures::future::poll_fn; // Gọi hàm poll_next_inbound / poll_new_outbound của yamux trong async fn
use std::env; // Đọc tham số dòng lệnh (server / agent / demo-web)
use std::error::Error; // Kiểu lỗi tổng quát Box<dyn Error>
use std::net::SocketAddr; // Địa chỉ IP:Port lắng nghe TCP
use std::sync::Arc; // Chia sẻ kênh mở stream Yamux tới các task đón user bên ngoài
use tokio::io::{self, AsyncReadExt, AsyncWriteExt}; // copy_bidirectional và đọc/ghi HTTP test
use tokio::net::{TcpListener, TcpStream}; // Socket TCP bất đồng bộ
use tokio::sync::{mpsc, oneshot, RwLock}; // Điều phối yêu cầu mở Yamux Stream mới từ các kết nối user
use tokio_util::compat::{FuturesAsyncReadCompatExt, TokioAsyncReadCompatExt}; // Cầu nối Tokio <-> Futures I/O
use yamux::{Config, Connection, Mode}; // Lõi ghép kênh Yamux

// Kiểu kênh gửi yêu cầu mở 1 Yamux Stream mới (trả kết quả qua oneshot)
type StreamRequester = mpsc::Sender<oneshot::Sender<Result<yamux::Stream, yamux::ConnectionError>>>;

// =========================================================================
// 1. TUNNEL SERVER (Chạy trên VPS có IP công khai)
// =========================================================================
async fn run_server(control_addr: SocketAddr, public_addr: SocketAddr) -> Result<(), Box<dyn Error>> {
    let control_listener = TcpListener::bind(control_addr).await?;
    let public_listener = TcpListener::bind(public_addr).await?;

    // Lưu kênh yêu cầu mở luồng tới Agent đang kết nối hiện tại
    let active_agent: Arc<RwLock<Option<StreamRequester>>> = Arc::new(RwLock::new(None));

    println!("[TUNNEL SERVER] Cong dieu khien (Agent) : {control_addr}");
    println!("[TUNNEL SERVER] Cong cong khai (Public) : {public_addr}");
    println!("[TUNNEL SERVER] Dang cho Local Agent ket noi vao...\n");

    // Task A: Đón kết nối từ Local Agent (nằm sau NAT) trên cổng điều khiển
    let agent_slot = Arc::clone(&active_agent);
    tokio::spawn(async move {
        loop {
            let Ok((tcp_stream, peer)) = control_listener.accept().await else {
                continue;
            };
            println!("[SERVER] Local Agent da ket noi tu {peer}!");

            // Bọc TcpStream thành Yamux Connection (phía Server dùng Mode::Server -> stream ID chẵn)
            let mut conn = Connection::new(tcp_stream.compat(), Config::default(), Mode::Server);
            let (req_tx, mut req_rx) =
                mpsc::channel::<oneshot::Sender<Result<yamux::Stream, yamux::ConnectionError>>>(64);

            *agent_slot.write().await = Some(req_tx);

            // Vòng lặp điều phối Yamux: vừa giữ kết nối sống (poll_next_inbound), vừa mở stream mới khi có User
            let slot_cleanup = Arc::clone(&agent_slot);
            tokio::spawn(async move {
                loop {
                    tokio::select! {
                        // Nhánh 1: Có User bên ngoài kết nối vào -> mở 1 Yamux Stream đi ngược về Agent
                        Some(reply_tx) = req_rx.recv() => {
                            let res = poll_fn(|cx| conn.poll_new_outbound(cx)).await;
                            let is_err = res.is_err();
                            let _ = reply_tx.send(res);
                            if is_err {
                                break;
                            }
                        }
                        // Nhánh 2: Duy trì tiến trình đọc frame điều khiển Yamux (Ping, WindowUpdate, Close)
                        inbound = poll_fn(|cx| conn.poll_next_inbound(cx)) => {
                            match inbound {
                                Some(Ok(_)) => {} // Agent không chủ động mở luồng ngược lên Server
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

    // Task B: Đón kết nối từ người dùng bên ngoài trên cổng Public (18080)
    loop {
        let (mut user_stream, user_peer) = public_listener.accept().await?;
        let agent_ref = Arc::clone(&active_agent);

        tokio::spawn(async move {
            // Lấy kênh điều khiển của Agent hiện tại
            let maybe_tx = agent_ref.read().await.clone();
            let Some(req_tx) = maybe_tx else {
                let _ = user_stream
                    .write_all(b"HTTP/1.1 503 Service Unavailable\r\n\r\nChua co Local Agent ket noi!\n")
                    .await;
                return;
            };

            // Yêu cầu mở 1 Yamux Stream mới xuyên qua đường hầm tới Agent
            let (reply_tx, reply_rx) = oneshot::channel();
            if req_tx.send(reply_tx).await.is_err() {
                return;
            }

            match reply_rx.await {
                Ok(Ok(yamux_stream)) => {
                    println!("[PUBLIC -> TUNNEL] {user_peer} da duoc ghep vao Yamux stream");
                    let mut tunnel_io = yamux_stream.compat(); // Đổi sang Tokio AsyncRead/AsyncWrite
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
// 2. LOCAL AGENT (Chạy trên máy local sau NAT, nối ra VPS và đẩy vào dịch vụ nội bộ)
// =========================================================================
async fn run_agent(server_addr: SocketAddr, local_target: SocketAddr) -> Result<(), Box<dyn Error>> {
    println!("[LOCAL AGENT] Dang ket noi toi Tunnel Server {server_addr}...");
    let tcp_stream = TcpStream::connect(server_addr).await?;
    println!("[LOCAL AGENT] Da thiet lap duong ham! Chuyen tiep luu luong vao {local_target}\n");

    // Phía Agent dùng Mode::Client (stream ID lẻ)
    let mut conn = Connection::new(tcp_stream.compat(), Config::default(), Mode::Client);

    // Chờ nhận từng Yamux Stream do Server mở ngược về khi có người dùng bên ngoài truy cập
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

    println!("[LOCAL AGENT] Duong ham da dong.");
    Ok(())
}

// =========================================================================
// 3. DEMO WEB SERVER NỘI BỘ (Tích hợp sẵn trên 127.0.0.1:8000 để test nhanh)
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
            run_server(ctrl, pub_addr).await?;
        }
        "agent" => {
            let srv: SocketAddr = args.get(1).map(String::as_str).unwrap_or("127.0.0.1:17000").parse()?;
            let local: SocketAddr = args.get(2).map(String::as_str).unwrap_or("127.0.0.1:8000").parse()?;
            run_agent(srv, local).await?;
        }
        "demo-web" => {
            let addr: SocketAddr = args.get(1).map(String::as_str).unwrap_or("127.0.0.1:8000").parse()?;
            run_demo_web(addr).await?;
        }
        _ => {
            println!("Cach dung:");
            println!("  1) Dich vu Local : cargo run -- demo-web [127.0.0.1:8000]");
            println!("  2) Tunnel Server : cargo run -- server [127.0.0.1:17000] [127.0.0.1:18080]");
            println!("  3) Local Agent   : cargo run -- agent [127.0.0.1:17000] [127.0.0.1:8000]");
        }
    }

    Ok(())
}

// 4. Chạy và kiểm tra trên 4 cửa sổ PowerShell
// Terminal 1 (Dịch vụ Web nội bộ chạy sau NAT ở cổng 8000):
// cargo run -- demo-web
// Terminal 2 (Tunnel Server — giả lập VPS mở cổng Public 18080):
// cargo run -- server
// Terminal 3 (Local Agent — nối ngược ra 17000 để phơi cổng 8000):
// cargo run -- agent
// Terminal 4 (Người dùng bên ngoài gọi vào cổng Public 18080 của Server):
// curl.exe http://127.0.0.1:18080
// (Kết quả: nhận được Xin chao tu dich vu Local nam sau NAT (qua mini-ngrok-tunnel)! — lưu lượng đã đi từ 18080 $\rightarrow$ Yamux Stream $\rightarrow$ Agent $\rightarrow$ 127.0.0.1:8000.)

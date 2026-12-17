use bytes::{BufMut, Bytes, BytesMut}; // Đóng gói khung MSG và chia sẻ zero-copy qua kênh mpsc
use std::collections::HashMap; // Quản lý danh sách subscriber theo subject
use std::env; // Đọc tham số dòng lệnh (server / sub / pub)
use std::error::Error; // Kiểu lỗi tổng quát Box<dyn Error>
use std::net::SocketAddr; // Địa chỉ TCP lắng nghe (mặc định 127.0.0.1:4222)
use std::sync::atomic::{AtomicU64, Ordering}; // Sinh Client ID duy nhất
use std::sync::Arc; // Chia sẻ trạng thái Broker giữa các kết nối TCP
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, RwLock};

static NEXT_CLIENT_ID: AtomicU64 = AtomicU64::new(1);

// Đại diện cho 1 lượt đăng ký (SUB) của 1 Client cụ thể
#[derive(Clone)]
struct Subscription {
    client_id: u64,              // Định danh kết nối TCP của subscriber
    sid: String,                 // Subscription ID do Client tự đặt (vd: "1", "sub-a")
    tx: mpsc::UnboundedSender<Bytes>, // Kênh đẩy dữ liệu bất đồng bộ ra socket của Client đó
}

// Trạng thái dùng chung của NATS Broker: Subject -> Danh sách các Subscription
struct BrokerState {
    // Key: tên subject (vd: "sensors.temp"), Value: danh sách các client đang lắng nghe
    subs: RwLock<HashMap<String, Vec<Subscription>>>,
}

impl BrokerState {
    fn new() -> Self {
        Self {
            subs: RwLock::new(HashMap::new()),
        }
    }

    // Đăng ký 1 subject mới cho client
    async fn subscribe(&self, subject: String, sub: Subscription) {
        let mut map = self.subs.write().await;
        map.entry(subject).or_default().push(sub);
    }

    // Hủy 1 subscription theo (client_id, sid)
    async fn unsubscribe(&self, client_id: u64, sid: &str) {
        let mut map = self.subs.write().await;
        for list in map.values_mut() {
            list.retain(|s| !(s.client_id == client_id && s.sid == sid));
        }
        map.retain(|_, list| !list.is_empty());
    }

    // Dọn sạch toàn bộ subscription khi Client ngắt kết nối TCP
    async fn remove_client(&self, client_id: u64) {
        let mut map = self.subs.write().await;
        for list in map.values_mut() {
            list.retain(|s| s.client_id != client_id);
        }
        map.retain(|_, list| !list.is_empty());
    }

    // Phát tán tin nhắn tới toàn bộ subscriber đang lắng nghe đúng subject
    async fn publish(&self, subject: &str, reply_to: Option<&str>, payload: &[u8]) -> usize {
        let map = self.subs.read().await;
        let Some(subscribers) = map.get(subject) else {
            return 0;
        };

        let mut delivered = 0;
        for sub in subscribers {
            // Khung chuẩn NATS: MSG <subject> <sid> [reply-to] <#bytes>\r\n[payload]\r\n
            let mut frame = BytesMut::with_capacity(64 + payload.len());
            if let Some(reply) = reply_to {
                frame.put_slice(
                    format!("MSG {subject} {} {reply} {}\r\n", sub.sid, payload.len()).as_bytes(),
                );
            } else {
                frame.put_slice(
                    format!("MSG {subject} {} {}\r\n", sub.sid, payload.len()).as_bytes(),
                );
            }
            frame.put_slice(payload);
            frame.put_slice(b"\r\n");

            if sub.tx.send(frame.freeze()).is_ok() {
                delivered += 1;
            }
        }
        delivered
    }
}

// =========================================================================
// 1. NATS SERVER (Xử lý từng kết nối Client theo giao thức NATS Wire Protocol)
// =========================================================================
async fn handle_client(
    stream: TcpStream,
    broker: Arc<BrokerState>,
    listen_addr: SocketAddr,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let client_id = NEXT_CLIENT_ID.fetch_add(1, Ordering::Relaxed);
    let peer = stream.peer_addr()?;
    println!("[NATS SERVER] Client #{client_id} ket noi tu {peer}");

    let (read_half, mut write_half) = stream.into_split();
    let (tx, mut rx) = mpsc::unbounded_channel::<Bytes>();

    // Task ghi riêng biệt: mọi khung INFO / PONG / +OK / MSG đều đi qua kênh mpsc này
    let writer_task = tokio::spawn(async move {
        while let Some(chunk) = rx.recv().await {
            if write_half.write_all(&chunk).await.is_err() {
                break;
            }
        }
    });

    // Bước bắt buộc của NATS: Server gửi ngay gói INFO JSON khi Client vừa kết nối
    let info_line = format!(
        "INFO {{\"server_id\":\"MINI_NATS_RUST\",\"version\":\"0.1.0\",\"proto\":1,\"host\":\"{}\",\"port\":{},\"max_payload\":1048576}}\r\n",
        listen_addr.ip(),
        listen_addr.port()
    );
    let _ = tx.send(Bytes::from(info_line));

    let mut reader = BufReader::new(read_half);
    let mut verbose = false; // Nếu Client gửi CONNECT {"verbose":true} thì mới trả +OK
    let mut line = String::new();

    loop {
        line.clear();
        let n = reader.read_line(&mut line).await?;
        if n == 0 {
            break; // Client đóng kết nối TCP
        }

        let trimmed = line.trim_end_matches(&['\r', '\n'][..]);
        if trimmed.is_empty() {
            continue;
        }

        let mut parts = trimmed.split_whitespace();
        let Some(cmd) = parts.next() else {
            continue;
        };

        match cmd.to_ascii_uppercase().as_str() {
            "CONNECT" => {
                // Kiểm tra nhanh tùy chọn verbose trong JSON của gói CONNECT
                if trimmed.contains("\"verbose\":true") {
                    verbose = true;
                }
                if verbose {
                    let _ = tx.send(Bytes::from_static(b"+OK\r\n"));
                }
            }
            "PING" => {
                let _ = tx.send(Bytes::from_static(b"PONG\r\n"));
            }
            "PONG" => {}
            "SUB" => {
                // Cú pháp: SUB <subject> [queue_group] <sid>
                let args: Vec<&str> = parts.collect();
                if args.len() >= 2 {
                    let subject = args[0].to_string();
                    let sid = args[args.len() - 1].to_string();
                    broker
                        .subscribe(
                            subject.clone(),
                            Subscription {
                                client_id,
                                sid: sid.clone(),
                                tx: tx.clone(),
                            },
                        )
                        .await;
                    println!("[SUB  | #{client_id}] subject='{subject}' sid='{sid}'");
                    if verbose {
                        let _ = tx.send(Bytes::from_static(b"+OK\r\n"));
                    }
                } else {
                    let _ = tx.send(Bytes::from_static(b"-ERR 'Invalid SUB syntax'\r\n"));
                }
            }
            "UNSUB" => {
                if let Some(sid) = parts.next() {
                    broker.unsubscribe(client_id, sid).await;
                    println!("[UNSUB| #{client_id}] sid='{sid}'");
                    if verbose {
                        let _ = tx.send(Bytes::from_static(b"+OK\r\n"));
                    }
                }
            }
            "PUB" => {
                // Cú pháp: PUB <subject> [reply-to] <#bytes>\r\n[payload]\r\n
                let args: Vec<&str> = parts.collect();
                let (subject, reply_to, byte_len) = match args.len() {
                    2 => (args[0], None, args[1].parse::<usize>().unwrap_or(0)),
                    3 => (args[0], Some(args[1]), args[2].parse::<usize>().unwrap_or(0)),
                    _ => {
                        let _ = tx.send(Bytes::from_static(b"-ERR 'Invalid PUB syntax'\r\n"));
                        continue;
                    }
                };

                // Đọc chính xác `byte_len` byte payload + 2 byte kết thúc `\r\n`
                let mut payload = vec![0u8; byte_len];
                reader.read_exact(&mut payload).await?;
                let mut crlf = [0u8; 2];
                reader.read_exact(&mut crlf).await?;

                let delivered = broker.publish(subject, reply_to, &payload).await;
                println!(
                    "[PUB  | #{client_id}] subject='{subject}' | {byte_len} B -> giao cho {delivered} sub"
                );
                if verbose {
                    let _ = tx.send(Bytes::from_static(b"+OK\r\n"));
                }
            }
            _ => {
                let _ = tx.send(Bytes::from_static(b"-ERR 'Unknown Protocol Operation'\r\n"));
            }
        }
    }

    broker.remove_client(client_id).await;
    drop(tx);
    let _ = writer_task.await;
    println!("[NATS SERVER] Client #{client_id} ({peer}) da ngat ket noi.");
    Ok(())
}

async fn run_server(addr: SocketAddr) -> Result<(), Box<dyn Error>> {
    let listener = TcpListener::bind(addr).await?;
    let broker = Arc::new(BrokerState::new());
    println!("[MINI-NATS SERVER] Dang lang nghe tai nats://{addr}\n");

    loop {
        let (stream, _) = listener.accept().await?;
        let broker_ref = Arc::clone(&broker);
        tokio::spawn(async move {
            if let Err(e) = handle_client(stream, broker_ref, addr).await {
                eprintln!("[NATS ERR] {e}");
            }
        });
    }
}

// =========================================================================
// 2. CLI TEST TÍCH HỢP (`sub` và `pub` dùng đúng dây giao thức NATS thuần)
// =========================================================================
async fn run_sub_client(addr: SocketAddr, subject: &str) -> Result<(), Box<dyn Error>> {
    let stream = TcpStream::connect(addr).await?;
    let (read_half, mut write_half) = stream.into_split();
    let mut reader = BufReader::new(read_half);

    // Đọc dòng INFO đầu tiên từ Server
    let mut line = String::new();
    reader.read_line(&mut line).await?;
    println!("[SUB CLIENT] Nhan tu Server: {}", line.trim());

    // Gửi CONNECT + SUB + PING
    let handshake = format!("CONNECT {{\"verbose\":false}}\r\nSUB {subject} 1\r\nPING\r\n");
    write_half.write_all(handshake.as_bytes()).await?;
    println!("[SUB CLIENT] Dang lang nghe subject '{subject}'...\n");

    loop {
        line.clear();
        if reader.read_line(&mut line).await? == 0 {
            break;
        }
        let trimmed = line.trim();
        if trimmed == "PONG" {
            println!("[SUB CLIENT] PING -> PONG OK!");
        } else if trimmed.starts_with("MSG ") {
            let parts: Vec<&str> = trimmed.split_whitespace().collect();
            let byte_len: usize = parts.last().and_then(|s| s.parse().ok()).unwrap_or(0);
            let mut payload = vec![0u8; byte_len];
            reader.read_exact(&mut payload).await?;
            let mut crlf = [0u8; 2];
            reader.read_exact(&mut crlf).await?;
            println!(
                "[MSG <- {}] {}",
                parts.get(1).unwrap_or(&""),
                String::from_utf8_lossy(&payload)
            );
        }
    }
    Ok(())
}

async fn run_pub_client(addr: SocketAddr, subject: &str, msg: &str) -> Result<(), Box<dyn Error>> {
    let mut stream = TcpStream::connect(addr).await?;
    let mut buf = [0u8; 512];
    let _ = stream.read(&mut buf).await?; // Đọc bỏ dòng INFO ban đầu

    let frame = format!(
        "CONNECT {{\"verbose\":false}}\r\nPUB {subject} {}\r\n{msg}\r\nPING\r\n",
        msg.len()
    );
    stream.write_all(frame.as_bytes()).await?;
    let n = stream.read(&mut buf).await?;
    println!(
        "[PUB CLIENT] Da gui '{msg}' len '{subject}' | Server: {}",
        String::from_utf8_lossy(&buf[..n]).trim()
    );
    Ok(())
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = env::args().skip(1).collect();
    let mode = args.first().map(String::as_str).unwrap_or("server");
    let default_addr: SocketAddr = "127.0.0.1:4222".parse()?;

    match mode {
        "server" => {
            let addr: SocketAddr = args
                .get(1)
                .map(String::as_str)
                .unwrap_or("127.0.0.1:4222")
                .parse()?;
            run_server(addr).await?;
        }
        "sub" => {
            let subject = args.get(1).map(String::as_str).unwrap_or("sensors.temp");
            run_sub_client(default_addr, subject).await?;
        }
        "pub" => {
            let subject = args.get(1).map(String::as_str).unwrap_or("sensors.temp");
            let msg = args.get(2).map(String::as_str).unwrap_or("temp=28.5C");
            run_pub_client(default_addr, subject, msg).await?;
        }
        _ => {
            println!("Cach dung:");
            println!("  1) NATS Server : cargo run -- server [127.0.0.1:4222]");
            println!("  2) Subscriber  : cargo run -- sub <subject>");
            println!("  3) Publisher   : cargo run -- pub <subject> \"<noi_dung>\"");
        }
    }

    Ok(())
}


// 4. Chạy và kiểm tra trên 3 cửa sổ PowerShell
// Terminal 1 (Chạy Mini NATS Server trên cổng chuẩn 4222):
// cargo run -- server
// Terminal 2 (Mở Subscriber lắng nghe sensors.temp):
// cargo run -- sub sensors.temp
// Terminal 3 (Bắn tin nhắn lên sensors.temp):
// cargo run -- pub sensors.temp "Nhiet do CPU: 45.2 C"
// (Nếu máy bạn có cài nats CLI chính chủ, có thể chạy thẳng nats sub sensors.temp và nats pub sensors.temp "hello" vào đúng server Rust này.)

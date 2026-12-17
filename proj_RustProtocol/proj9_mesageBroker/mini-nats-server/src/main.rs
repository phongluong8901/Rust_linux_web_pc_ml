// Sang Bước 2 (bước cuối của mini-nats-server): bổ sung Wildcard Matching (* và >) và Queue Groups (cân bằng tải Round-Robin — nhiều worker cùng nghe 1 Queue Group nhưng mỗi tin nhắn chỉ được giao cho đúng 1 worker).

use bytes::{BufMut, Bytes, BytesMut};
use std::collections::HashMap;
use std::env;
use std::error::Error;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering}; // [M] Thêm AtomicUsize để chia tải Round-Robin cho Queue Group
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, RwLock};

static NEXT_CLIENT_ID: AtomicU64 = AtomicU64::new(1);

// [M] Kiểm tra khớp tên miền NATS: '*' khớp đúng 1 token, '>' khớp 1 hoặc nhiều token ở cuối
fn subject_matches(pattern: &str, subject: &str) -> bool { // [M]
    let mut p_tokens = pattern.split('.');
    let mut s_tokens = subject.split('.');

    while let Some(p) = p_tokens.next() {
        if p == ">" {
            // '>' phải nằm ở cuối pattern và khớp ít nhất 1 token còn lại của subject
            return s_tokens.next().is_some();
        }
        match s_tokens.next() {
            Some(s) if p == "*" || p == s => continue,
            _ => return false,
        }
    }
    s_tokens.next().is_none()
}

#[derive(Clone)]
struct Subscription {
    client_id: u64,
    subject: String,             // [M] Lưu mẫu subject (có thể chứa '*' hoặc '>') để so khớp động
    queue_group: Option<String>, // [M] Tên Queue Group nếu có (vd: "workers")
    sid: String,
    tx: mpsc::UnboundedSender<Bytes>,
}

struct BrokerState {
    // [M] Lưu danh sách phẳng để duyệt so khớp Wildcard linh hoạt
    subs: RwLock<Vec<Subscription>>,
    // [M] Bộ đếm xoay vòng Round-Robin cho các Queue Group
    rr_counter: AtomicUsize,
}

impl BrokerState {
    fn new() -> Self {
        Self {
            subs: RwLock::new(Vec::new()),
            rr_counter: AtomicUsize::new(0),
        }
    }

    async fn subscribe(&self, sub: Subscription) {
        self.subs.write().await.push(sub);
    }

    async fn unsubscribe(&self, client_id: u64, sid: &str) {
        self.subs
            .write()
            .await
            .retain(|s| !(s.client_id == client_id && s.sid == sid));
    }

    async fn remove_client(&self, client_id: u64) {
        self.subs.write().await.retain(|s| s.client_id != client_id);
    }

    // [M] Đóng gói khung MSG chuẩn NATS và gửi tới 1 subscriber cụ thể
    fn send_msg(sub: &Subscription, subject: &str, reply_to: Option<&str>, payload: &[u8]) -> bool {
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
        sub.tx.send(frame.freeze()).is_ok()
    }

    // [M] Phát tán hỗ trợ đồng thời Wildcard + Queue Group (Round-Robin)
    async fn publish(&self, subject: &str, reply_to: Option<&str>, payload: &[u8]) -> usize {
        let subs = self.subs.read().await;
        let mut delivered = 0;

        // Gom nhóm các subscriber có Queue Group riêng biệt để chỉ chọn 1 worker/nhóm
        let mut queue_groups: HashMap<&str, Vec<&Subscription>> = HashMap::new();

        for sub in subs.iter() {
            if !subject_matches(&sub.subject, subject) {
                continue;
            }
            match sub.queue_group.as_deref() {
                None => {
                    // Subscriber thường: phát tán (fan-out) tới tất cả
                    if Self::send_msg(sub, subject, reply_to, payload) {
                        delivered += 1;
                    }
                }
                Some(group) => {
                    queue_groups.entry(group).or_default().push(sub);
                }
            }
        }

        // Với mỗi Queue Group, chọn đúng 1 subscriber theo lượt Round-Robin
        for (_group_name, members) in queue_groups {
            let idx = self.rr_counter.fetch_add(1, Ordering::Relaxed) % members.len();
            if Self::send_msg(members[idx], subject, reply_to, payload) {
                delivered += 1;
            }
        }

        delivered
    }
}

// =========================================================================
// 1. NATS SERVER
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

    let writer_task = tokio::spawn(async move {
        while let Some(chunk) = rx.recv().await {
            if write_half.write_all(&chunk).await.is_err() {
                break;
            }
        }
    });

    let info_line = format!(
        "INFO {{\"server_id\":\"MINI_NATS_RUST\",\"version\":\"0.2.0\",\"proto\":1,\"host\":\"{}\",\"port\":{},\"max_payload\":1048576}}\r\n",
        listen_addr.ip(),
        listen_addr.port()
    );
    let _ = tx.send(Bytes::from(info_line));

    let mut reader = BufReader::new(read_half);
    let mut verbose = false;
    let mut line = String::new();

    loop {
        line.clear();
        let n = reader.read_line(&mut line).await?;
        if n == 0 {
            break;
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
                // [M] Hỗ trợ đủ 2 dạng: `SUB <subject> <sid>` và `SUB <subject> <queue_group> <sid>`
                let args: Vec<&str> = parts.collect();
                let parsed = match args.len() {
                    2 => Some((args[0].to_string(), None, args[1].to_string())),
                    3 => Some((
                        args[0].to_string(),
                        Some(args[1].to_string()),
                        args[2].to_string(),
                    )),
                    _ => None,
                };

                if let Some((subject, queue_group, sid)) = parsed {
                    println!(
                        "[SUB  | #{client_id}] subject='{subject}' queue={queue_group:?} sid='{sid}'"
                    );
                    broker
                        .subscribe(Subscription {
                            client_id,
                            subject,
                            queue_group,
                            sid,
                            tx: tx.clone(),
                        })
                        .await;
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
                let args: Vec<&str> = parts.collect();
                let (subject, reply_to, byte_len) = match args.len() {
                    2 => (args[0], None, args[1].parse::<usize>().unwrap_or(0)),
                    3 => (args[0], Some(args[1]), args[2].parse::<usize>().unwrap_or(0)),
                    _ => {
                        let _ = tx.send(Bytes::from_static(b"-ERR 'Invalid PUB syntax'\r\n"));
                        continue;
                    }
                };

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
    println!("[MINI-NATS SERVER] Dang lang nghe tai nats://{addr} (Wildcard * / > + Queue Groups)\n");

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
// 2. CLI TEST TÍCH HỢP (Hỗ trợ truyền thêm Queue Group cho lệnh `sub`)
// =========================================================================
async fn run_sub_client(
    addr: SocketAddr,
    subject: &str,
    queue: Option<&str>, // [M] Tùy chọn tham gia Queue Group
) -> Result<(), Box<dyn Error>> {
    let stream = TcpStream::connect(addr).await?;
    let (read_half, mut write_half) = stream.into_split();
    let mut reader = BufReader::new(read_half);

    let mut line = String::new();
    reader.read_line(&mut line).await?;
    println!("[SUB CLIENT] Nhan tu Server: {}", line.trim());

    let sub_cmd = match queue { // [M]
        Some(q) => format!("SUB {subject} {q} 1"),
        None => format!("SUB {subject} 1"),
    };
    let handshake = format!("CONNECT {{\"verbose\":false}}\r\n{sub_cmd}\r\nPING\r\n");
    write_half.write_all(handshake.as_bytes()).await?;
    println!("[SUB CLIENT] Dang lang nghe '{subject}' (queue={queue:?})...\n");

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
    let _ = stream.read(&mut buf).await?;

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
            let subject = args.get(1).map(String::as_str).unwrap_or("sensors.*");
            let queue = args.get(2).map(String::as_str); // [M]
            run_sub_client(default_addr, subject, queue).await?;
        }
        "pub" => {
            let subject = args.get(1).map(String::as_str).unwrap_or("sensors.temp");
            let msg = args.get(2).map(String::as_str).unwrap_or("temp=28.5C");
            run_pub_client(default_addr, subject, msg).await?;
        }
        _ => {
            println!("Cach dung:");
            println!("  1) NATS Server : cargo run -- server [127.0.0.1:4222]");
            println!("  2) Subscriber  : cargo run -- sub <subject> [queue_group]"); // [M]
            println!("  3) Publisher   : cargo run -- pub <subject> \"<noi_dung>\"");
        }
    }

    Ok(())
}

// 2. Chạy và kiểm chứng Wildcard + Queue Groups
// Terminal 1 (NATS Server):
// cargo run -- server
// Terminal 2 (Worker 1 tham gia Queue Group workers với Wildcard jobs.*):
// cargo run -- sub "jobs.*" workers
// Terminal 3 (Worker 2 cùng tham gia Queue Group workers):
// cargo run -- sub "jobs.*" workers
// Terminal 4 (Bắn liên tiếp 4 job — quan sát Worker 1 và Worker 2 luân phiên nhận 2 job mỗi bên):
// cargo run -- pub jobs.email "Task #1"
// cargo run -- pub jobs.sms   "Task #2"
// cargo run -- pub jobs.push  "Task #3"
// cargo run -- pub jobs.email "Task #4"

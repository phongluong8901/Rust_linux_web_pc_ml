// Sang Bước 4 (Bước cuối của rust-hub): Tự viết Worker Agent thuần Rust — tự bắt tay WebSocket phía Client, tự đóng gói frame có MASK, tự kết nối lại khi rớt mạng (Auto-Reconnect), thực thi lệnh EXEC:<cmd> bất đồng bộ và trả kết quả về Master.

// Để dùng chung 1 file thực thi (rust-hub.exe) cho cả 2 vai trò, ta chỉ cần:

// Nâng cấp try_decode_frame và encode_ws_frame thêm cờ mask: bool (Master nhận frame có mask & gửi frame không mask; Worker ngược lại).

// Thêm chế độ chạy CLI: cargo run -- master và cargo run -- worker <ten_may>.

use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use bytes::{Buf, BytesMut};
use sha1::{Digest, Sha1};
use std::collections::HashMap;
use std::env; // [MỚI] Đọc tham số CLI để chọn chạy vai trò `master` hay `worker`
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH}; // [MỚI] Lấy timestamp tạo Masking-Key nhanh không cần crate rand
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::process::Command; // [MỚI] Chạy lệnh hệ thống bất đồng bộ để không làm treo vòng lặp WebSocket của Worker
use tokio::sync::{mpsc, RwLock};

const LISTEN_ADDR: &str = "127.0.0.1:18080";
const MASTER_API_KEY: &str = "super-secret-hub-key";
const MAX_HEADER_BYTES: usize = 8 * 1024;
const WS_GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";

const HEARTBEAT_INTERVAL_SECS: u64 = 10;
const HEARTBEAT_TIMEOUT_SECS: u64 = 25;
const RECONNECT_DELAY_SECS: u64 = 3; // [MỚI] Thời gian chờ trước khi Worker tự kết nối lại khi mất mạng (3 giây)

const OP_TEXT: u8 = 0x1;
const OP_BINARY: u8 = 0x2;
const OP_CLOSE: u8 = 0x8;
const OP_PING: u8 = 0x9;
const OP_PONG: u8 = 0xA;

type WorkerRegistry = Arc<RwLock<HashMap<String, mpsc::UnboundedSender<Vec<u8>>>>>;
static NEXT_WORKER_NUM: AtomicUsize = AtomicUsize::new(1);

// =========================================================================
// KHỐI 1: HTTP/1.1 PARSER (GIỮ NGUYÊN)
// =========================================================================
struct HttpRequest {
    method: String,
    path: String,
    version: String,
    headers: HashMap<String, String>,
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

fn parse_http_request(raw: &[u8]) -> Result<HttpRequest, &'static str> {
    let text = std::str::from_utf8(raw).map_err(|_| "Header khong phai UTF-8")?;
    let mut lines = text.split("\r\n");

    let request_line = lines.next().ok_or("Thieu Request Line")?;
    let mut parts = request_line.split_whitespace();
    let method = parts.next().ok_or("Thieu Method")?.to_string();
    let path = parts.next().ok_or("Thieu Path")?.to_string();
    let version = parts.next().ok_or("Thieu Version")?.to_string();

    if !version.starts_with("HTTP/1.") {
        return Err("Chi ho tro HTTP/1.x");
    }

    let mut headers = HashMap::new();
    for line in lines {
        if line.is_empty() {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }

    Ok(HttpRequest {
        method,
        path,
        version,
        headers,
    })
}

async fn send_http_response(
    stream: &mut TcpStream,
    status_code: u16,
    reason: &str,
    body: &str,
) -> tokio::io::Result<()> {
    let resp = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        status_code,
        reason,
        body.len(),
        body
    );
    stream.write_all(resp.as_bytes()).await?;
    stream.flush().await
}

// =========================================================================
// KHỐI 2 [CẬP NHẬT]: WEBSOCKET CODEC 2 CHIỀU (DÙNG CHUNG CHO MASTER & WORKER)
// =========================================================================
struct WsFrame {
    opcode: u8,
    payload: Vec<u8>,
}

fn compute_ws_accept(sec_key: &str) -> String {
    let mut hasher = Sha1::new();
    hasher.update(sec_key.trim().as_bytes());
    hasher.update(WS_GUID.as_bytes());
    BASE64.encode(hasher.finalize())
}

// [MỚI] Sinh 4 byte Masking-Key từ thời gian nano giây cho Frame chiều Worker -> Master
fn generate_mask_key() -> [u8; 4] {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0x1234_5678);
    nanos.to_be_bytes()
}

// [MỚI] Thêm tham số `expect_masked`: Master truyền `true`, Worker truyền `false`
fn try_decode_frame(buf: &mut BytesMut, expect_masked: bool) -> Result<Option<WsFrame>, &'static str> {
    if buf.len() < 2 {
        return Ok(None);
    }

    let b0 = buf[0];
    let b1 = buf[1];
    let opcode = b0 & 0x0F;
    let masked = (b1 & 0x80) != 0;
    let len_byte = b1 & 0x7F;

    if masked != expect_masked { // [MỚI] Kiểm tra đúng chiều RFC 6455 (Client phải mask, Server không mask)
        return Err("RFC 6455: Trang thai bit MASK khong dung vai tro");
    }

    let (payload_len, mut pos) = if len_byte <= 125 {
        (len_byte as usize, 2)
    } else if len_byte == 126 {
        if buf.len() < 4 {
            return Ok(None);
        }
        (u16::from_be_bytes([buf[2], buf[3]]) as usize, 4)
    } else {
        if buf.len() < 10 {
            return Ok(None);
        }
        (
            u64::from_be_bytes([
                buf[2], buf[3], buf[4], buf[5], buf[6], buf[7], buf[8], buf[9],
            ]) as usize,
            10,
        )
    };

    let mask_bytes = if masked { 4 } else { 0 }; // [MỚI] Chỉ cộng thêm 4 byte Masking-Key nếu bit MASK = 1
    let total_len = pos + mask_bytes + payload_len;
    if buf.len() < total_len {
        return Ok(None);
    }

    let mut payload = if masked {
        let mask_key = [buf[pos], buf[pos + 1], buf[pos + 2], buf[pos + 3]];
        pos += 4;
        let mut data = buf[pos..pos + payload_len].to_vec();
        for (i, byte) in data.iter_mut().enumerate() {
            *byte ^= mask_key[i % 4];
        }
        data
    } else {
        buf[pos..pos + payload_len].to_vec() // [MỚI] Frame từ Server không mask -> đọc thẳng payload
    };

    buf.advance(total_len);
    Ok(Some(WsFrame { opcode, payload }))
}

// [MỚI] Thêm tham số `mask`: Master truyền `false`, Worker truyền `true`
fn encode_ws_frame(opcode: u8, payload: &[u8], mask: bool) -> Vec<u8> {
    let mut frame = Vec::with_capacity(14 + payload.len());
    frame.push(0x80 | (opcode & 0x0F));

    let mask_bit: u8 = if mask { 0x80 } else { 0x00 }; // [MỚI] Bật bit cao nhất (0x80) nếu là Client gửi
    let len = payload.len();
    if len <= 125 {
        frame.push(mask_bit | (len as u8));
    } else if len <= 65535 {
        frame.push(mask_bit | 126);
        frame.extend_from_slice(&(len as u16).to_be_bytes());
    } else {
        frame.push(mask_bit | 127);
        frame.extend_from_slice(&(len as u64).to_be_bytes());
    }

    if mask { // [MỚI] Chèn 4 byte Masking-Key và mã hóa XOR từng byte payload
        let key = generate_mask_key();
        frame.extend_from_slice(&key);
        for (i, &b) in payload.iter().enumerate() {
            frame.push(b ^ key[i % 4]);
        }
    } else {
        frame.extend_from_slice(payload);
    }
    frame
}

// =========================================================================
// KHỐI 3: MASTER HUB (GIỮ TỪ BƯỚC 3, CẬP NHẬT CỜ MASK)
// =========================================================================
async fn run_master_ws_loop(
    mut stream: TcpStream,
    mut buf: BytesMut,
    peer: std::net::SocketAddr,
    worker_id: String,
    registry: WorkerRegistry,
) {
    let (tx, mut rx) = mpsc::unbounded_channel::<Vec<u8>>();
    registry.write().await.insert(worker_id.clone(), tx);
    println!("\n[HUB] (+) Worker '{}' da ket noi tu {}", worker_id, peer);

    let mut ping_ticker = tokio::time::interval(Duration::from_secs(HEARTBEAT_INTERVAL_SECS));
    let mut last_seen = Instant::now();

    'ws_loop: loop {
        loop {
            match try_decode_frame(&mut buf, true) { // Master luôn yêu cầu Worker gửi frame có MASK = true
                Ok(Some(frame)) => {
                    last_seen = Instant::now();
                    match frame.opcode {
                        OP_TEXT => {
                            let text = String::from_utf8_lossy(&frame.payload);
                            println!("\n[Worker '{}']\n{}", worker_id, text);
                        }
                        OP_BINARY => {
                            println!("\n[Worker '{}'] [BINARY {} bytes]", worker_id, frame.payload.len());
                        }
                        OP_PING => {
                            let pong = encode_ws_frame(OP_PONG, &frame.payload, false);
                            if stream.write_all(&pong).await.is_err() {
                                break 'ws_loop;
                            }
                        }
                        OP_PONG => {}
                        OP_CLOSE => {
                            let close = encode_ws_frame(OP_CLOSE, &[], false);
                            let _ = stream.write_all(&close).await;
                            break 'ws_loop;
                        }
                        _ => {}
                    }
                }
                Ok(None) => break,
                Err(e) => {
                    eprintln!("\n[HUB] [{}] Loi frame WS: {}", worker_id, e);
                    break 'ws_loop;
                }
            }
        }

        tokio::select! {
            read_res = stream.read_buf(&mut buf) => {
                match read_res {
                    Ok(0) | Err(_) => break 'ws_loop,
                    Ok(_) => {}
                }
            }
            Some(out_frame) = rx.recv() => {
                if stream.write_all(&out_frame).await.is_err() {
                    break 'ws_loop;
                }
            }
            _ = ping_ticker.tick() => {
                if last_seen.elapsed() > Duration::from_secs(HEARTBEAT_TIMEOUT_SECS) {
                    println!("\n[HUB] [TIMEOUT] Worker '{}' mat ket noi!", worker_id);
                    break 'ws_loop;
                }
                let ping_frame = encode_ws_frame(OP_PING, b"hb", false);
                if stream.write_all(&ping_frame).await.is_err() {
                    break 'ws_loop;
                }
            }
        }
    }

    registry.write().await.remove(&worker_id);
    println!("\n[HUB] (-) Worker '{}' da ngat ket noi.", worker_id);
}

async fn run_master_cli(registry: WorkerRegistry) {
    let mut reader = BufReader::new(tokio::io::stdin()).lines();

    println!("[CLI] Lenh dieu khien Master Hub:");
    println!("  list                      -> Xem danh sach Worker dang online");
    println!("  send <worker_id> <cmd>    -> Gui lenh xuong 1 Worker cu the");
    println!("  broadcast <cmd>           -> Gui lenh xuong TAT CA Worker\n");

    while let Ok(Some(line)) = reader.next_line().await {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        if trimmed == "list" {
            let map = registry.read().await;
            if map.is_empty() {
                println!("[CLI] Chua co Worker nao ket noi.");
            } else {
                println!("[CLI] Dang online ({} worker):", map.len());
                for id in map.keys() {
                    println!("  - {}", id);
                }
            }
            continue;
        }

        if let Some(rest) = trimmed.strip_prefix("send ") {
            if let Some((target_id, cmd)) = rest.split_once(' ') {
                let map = registry.read().await;
                if let Some(tx) = map.get(target_id) {
                    let payload = format!("EXEC:{}", cmd.trim());
                    let frame = encode_ws_frame(OP_TEXT, payload.as_bytes(), false);
                    let _ = tx.send(frame);
                    println!("[CLI] Da gui toi '{}': {}", target_id, payload);
                } else {
                    println!("[CLI] Khong tim thay Worker '{}'", target_id);
                }
            } else {
                println!("[CLI] Cu phap dung: send <worker_id> <cmd>");
            }
            continue;
        }

        if let Some(cmd) = trimmed.strip_prefix("broadcast ") {
            let payload = format!("EXEC:{}", cmd.trim());
            let frame = encode_ws_frame(OP_TEXT, payload.as_bytes(), false);
            let map = registry.read().await;
            for (id, tx) in map.iter() {
                let _ = tx.send(frame.clone());
                println!("[CLI] Broadcast -> '{}': {}", id, payload);
            }
            continue;
        }

        println!("[CLI] Lenh khong hop le. Dung: list | send <id> <cmd> | broadcast <cmd>");
    }
}

async fn handle_master_connection(
    mut stream: TcpStream,
    peer: std::net::SocketAddr,
    registry: WorkerRegistry,
) {
    let mut buf = BytesMut::with_capacity(4096);

    let header_end = loop {
        match stream.read_buf(&mut buf).await {
            Ok(0) => return,
            Ok(_) => {
                if let Some(pos) = find_header_end(&buf) {
                    break pos;
                }
                if buf.len() > MAX_HEADER_BYTES {
                    let _ = send_http_response(&mut stream, 431, "Header Too Large", "Header qua lon").await;
                    return;
                }
            }
            Err(_) => return,
        }
    };

    let req = match parse_http_request(&buf[..header_end]) {
        Ok(r) => r,
        Err(msg) => {
            let _ = send_http_response(&mut stream, 400, "Bad Request", msg).await;
            return;
        }
    };

    buf.advance(header_end + 4);

    match (req.method.as_str(), req.path.as_str()) {
        ("GET", "/health") => {
            let _ = send_http_response(&mut stream, 200, "OK", "rust-hub: OK\n").await;
        }
        ("GET", "/ws") => {
            let key_ok = req
                .headers
                .get("x-api-key")
                .map(|v| v == MASTER_API_KEY)
                .unwrap_or(false);
            if !key_ok {
                let _ = send_http_response(&mut stream, 401, "Unauthorized", "Invalid X-API-Key\n").await;
                return;
            }

            let is_ws = req
                .headers
                .get("upgrade")
                .map(|v| v.eq_ignore_ascii_case("websocket"))
                .unwrap_or(false);
            let sec_key = match req.headers.get("sec-websocket-key") {
                Some(k) if is_ws => k,
                _ => {
                    let _ = send_http_response(&mut stream, 400, "Bad Request", "Missing WS Upgrade\n").await;
                    return;
                }
            };

            let worker_id = req.headers.get("x-worker-id").cloned().unwrap_or_else(|| {
                let n = NEXT_WORKER_NUM.fetch_add(1, Ordering::Relaxed);
                format!("worker-{}", n)
            });

            let accept = compute_ws_accept(sec_key);
            let handshake = format!(
                "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {}\r\n\r\n",
                accept
            );
            if stream.write_all(handshake.as_bytes()).await.is_err() {
                return;
            }

            run_master_ws_loop(stream, buf, peer, worker_id, registry).await;
        }
        _ => {
            let _ = send_http_response(&mut stream, 404, "Not Found", "Not Found\n").await;
        }
    }
}

async fn run_master() -> tokio::io::Result<()> {
    let listener = TcpListener::bind(LISTEN_ADDR).await?;
    let registry: WorkerRegistry = Arc::new(RwLock::new(HashMap::new()));

    println!("[rust-hub] Master Hub dang lang nghe tai ws://{}/ws", LISTEN_ADDR);

    let cli_registry = Arc::clone(&registry);
    tokio::spawn(async move {
        run_master_cli(cli_registry).await;
    });

    loop {
        let (stream, peer) = listener.accept().await?;
        let reg = Arc::clone(&registry);
        tokio::spawn(async move {
            handle_master_connection(stream, peer, reg).await;
        });
    }
}

// =========================================================================
// KHỐI 4 [MỚI]: WORKER AGENT (TỰ HANDSHAKE, AUTO-RECONNECT & EXEC LỆNH)
// =========================================================================

// [MỚI] Thực thi lệnh hệ thống bất đồng bộ (tự nhận diện Windows cmd.exe / Linux sh)
async fn execute_shell_command(cmd_str: &str) -> String {
    let output = if cfg!(target_os = "windows") {
        Command::new("cmd.exe").args(["/C", cmd_str]).output().await // Chạy qua cmd.exe trên Windows
    } else {
        Command::new("sh").args(["-c", cmd_str]).output().await      // Chạy qua sh trên Linux/macOS
    };

    match output {
        Ok(out) => {
            let stdout = String::from_utf8_lossy(&out.stdout);
            let stderr = String::from_utf8_lossy(&out.stderr);
            let combined = format!("{}{}", stdout, stderr).trim().to_string();
            if combined.is_empty() {
                "(Lenh chay xong, khong co output)".to_string()
            } else {
                combined
            }
        }
        Err(e) => format!("Loi thuc thi lenh: {}", e),
    }
}

// [MỚI] Một phiên kết nối từ Worker tới Master (trả về khi mất kết nối để vòng lặp ngoài tự reconnect)
async fn connect_and_run_worker(master_addr: &str, worker_id: &str) -> Result<(), String> {
    let mut stream = TcpStream::connect(master_addr) // Mở kết nối TCP tới Master Hub
        .await
        .map_err(|e| format!("Khong noi duoc toi {}: {}", master_addr, e))?;

    // Tạo Sec-WebSocket-Key (16 byte mã hóa Base64 theo chuẩn RFC 6455)
    let raw_key = [0x42u8; 16];
    let sec_key = BASE64.encode(raw_key);
    let expected_accept = compute_ws_accept(&sec_key); // Tính trước giá trị Sec-WebSocket-Accept mong đợi

    // Tự ghép HTTP/1.1 Upgrade Request kèm X-API-Key và X-Worker-ID
    let req = format!(
        "GET /ws HTTP/1.1\r\nHost: {}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {}\r\nSec-WebSocket-Version: 13\r\nX-API-Key: {}\r\nX-Worker-ID: {}\r\n\r\n",
        master_addr, sec_key, MASTER_API_KEY, worker_id
    );
    stream
        .write_all(req.as_bytes())
        .await
        .map_err(|e| format!("Loi gui Handshake: {}", e))?;

    // Đọc phản hồi HTTP 101 từ Master
    let mut buf = BytesMut::with_capacity(4096);
    let header_end = loop {
        let n = stream
            .read_buf(&mut buf)
            .await
            .map_err(|e| format!("Loi doc Handshake: {}", e))?;
        if n == 0 {
            return Err("Master dong ket noi trong luc Handshake".to_string());
        }
        if let Some(pos) = find_header_end(&buf) {
            break pos;
        }
    };

    let resp_text = String::from_utf8_lossy(&buf[..header_end]);
    if !resp_text.starts_with("HTTP/1.1 101") || !resp_text.contains(&expected_accept) {
        return Err(format!("Handshake that bai:\n{}", resp_text)); // Từ chối nếu Master không trả 101 hoặc sai Accept
    }
    buf.advance(header_end + 4); // Bỏ phần HTTP 101 header, chuyển sang chế độ đọc WebSocket Frame

    println!("[Worker '{}'] Da ket noi thanh cong toi Master {}!", worker_id, master_addr);

    // Kênh nội bộ để các task thực thi lệnh đẩy kết quả về vòng lặp ghi socket
    let (tx, mut rx) = mpsc::unbounded_channel::<Vec<u8>>();

    loop {
        // Giải mã hết các frame Master gửi xuống (expect_masked = false)
        loop {
            match try_decode_frame(&mut buf, false) {
                Ok(Some(frame)) => match frame.opcode {
                    OP_TEXT => {
                        let text = String::from_utf8_lossy(&frame.payload).to_string();
                        println!("[Worker '{}'] Nhan lenh: {}", worker_id, text);

                        if let Some(cmd_str) = text.strip_prefix("EXEC:") {
                            let cmd_owned = cmd_str.to_string();
                            let tx_clone = tx.clone();
                            // Chạy lệnh trên 1 Tokio task riêng để Worker vẫn trả lời PING kịp thời
                            tokio::spawn(async move {
                                let out = execute_shell_command(&cmd_owned).await;
                                let frame = encode_ws_frame(OP_TEXT, out.as_bytes(), true); // Client gửi phải MASK = true
                                let _ = tx_clone.send(frame);
                            });
                        }
                    }
                    OP_PING => {
                        let pong = encode_ws_frame(OP_PONG, &frame.payload, true); // Trả lời PONG ngay để giữ kết nối sống
                        if stream.write_all(&pong).await.is_err() {
                            return Err("Loi gui PONG".to_string());
                        }
                    }
                    OP_CLOSE => {
                        let close = encode_ws_frame(OP_CLOSE, &[], true);
                        let _ = stream.write_all(&close).await;
                        return Err("Master yeu cau dong ket noi".to_string());
                    }
                    _ => {}
                },
                Ok(None) => break,
                Err(e) => return Err(format!("Loi giai ma frame: {}", e)),
            }
        }

        // Chờ đồng thời: đọc lệnh mới từ Master HOẶC gửi kết quả lệnh vừa chạy xong lên Master
        tokio::select! {
            read_res = stream.read_buf(&mut buf) => {
                match read_res {
                    Ok(0) => return Err("Mat ket noi TCP voi Master".to_string()),
                    Err(e) => return Err(format!("Loi IO: {}", e)),
                    Ok(_) => {}
                }
            }
            Some(out_frame) = rx.recv() => {
                if stream.write_all(&out_frame).await.is_err() {
                    return Err("Loi gui ket qua len Master".to_string());
                }
            }
        }
    }
}

// [MỚI] Vòng lặp Auto-Reconnect: hễ rớt mạng là ngủ 3 giây rồi tự kết nối lại
async fn run_worker(worker_id: String, master_addr: String) {
    println!("[Worker '{}'] Khoi dong. Master = {}", worker_id, master_addr);
    loop {
        if let Err(e) = connect_and_run_worker(&master_addr, &worker_id).await {
            eprintln!("[Worker '{}'] {} -> Thu ket noi lai sau {}s...", worker_id, e, RECONNECT_DELAY_SECS);
        }
        tokio::time::sleep(Duration::from_secs(RECONNECT_DELAY_SECS)).await;
    }
}

// =========================================================================
// KHỐI 5 [CẬP NHẬT]: MAIN — CHỌN CHẾ ĐỘ `master` HOẶC `worker`
// =========================================================================
#[tokio::main]
async fn main() -> tokio::io::Result<()> {
    match env::args().nth(1).as_deref() {
        Some("master") => run_master().await?,
        Some("worker") => {
            let worker_id = env::args().nth(2).unwrap_or_else(|| "win-worker-01".to_string());
            let master_addr = env::args().nth(3).unwrap_or_else(|| LISTEN_ADDR.to_string());
            run_worker(worker_id, master_addr).await;
        }
        _ => {
            println!("Cach dung rust-hub:");
            println!("  Master Hub : cargo run -- master");
            println!("  Worker     : cargo run -- worker <worker_id> [master_ip:port]");
        }
    }
    Ok(())
}

// Bài test thực chiến toàn bộ hệ thống rust-hub trên 3 cửa sổ PowerShell:Cửa sổ 1 (Master Hub):PowerShellcargo run -- master
// Cửa sổ 2 & Cửa sổ 3 (2 Worker kết nối ngược về Master):PowerShellcargo run -- worker win-pc-01
// PowerShellcargo run -- worker win-pc-02
// Trên Cửa sổ 1 (Master CLI), điều khiển cả 2 máy:Plaintextlist
// send win-pc-01 whoami
// broadcast hostname
// Test Auto-Reconnect: Bấm Ctrl+C tắt Master ở Cửa sổ 1 $\rightarrow$ thấy 2 Worker tự báo mất kết nối và đếm ngược 3 giây thử lại $\rightarrow$ chạy lại cargo run -- master, cả 2 Worker tự động nối lại ngay lập tức!

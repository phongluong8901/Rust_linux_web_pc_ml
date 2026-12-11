// Sang Bước 3: Master Hub quản lý nhiều Worker + Ping/Pong Heartbeat + CLI điều khiển từ xa.

// Ở bước này, ta nâng cấp Server thành một Master Hub thực thụ:
// Quản lý danh sách Worker (WorkerRegistry): Mỗi Worker kết nối lên (định danh qua header X-Worker-ID hoặc tự cấp worker-1, worker-2...) sẽ được lưu kèm một kênh gửi mpsc::UnboundedSender trong Arc<RwLock<HashMap<...>>>.
// Đa nhiệm 3 chiều bằng tokio::select!: Trên cùng 1 kết nối WebSocket, Server đồng thời:Đọc dữ liệu từ Worker gửi lên (read_buf).Đẩy lệnh từ Master CLI xuống Worker (rx.recv()).Bắn PING định kỳ mỗi 10 giây; nếu quá 25 giây không nhận được PONG $\rightarrow$ tự cắt kết nối coi như Worker đã chết.
// Master CLI: Chạy song song ngay trên terminal của Server với các lệnh list, send <worker_id> <cmd>, và broadcast <cmd>.

use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use bytes::{Buf, BytesMut};
use sha1::{Digest, Sha1};
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering}; // [MỚI] Bộ đếm nguyên tử để cấp ID tự động cho Worker
use std::sync::Arc; // [MỚI] Chia sẻ dữ liệu an toàn giữa nhiều Tokio task
use std::time::{Duration, Instant}; // [MỚI] Đo thời gian cho cơ chế Ping/Pong Heartbeat
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader}; // [MỚI] Đọc từng dòng lệnh từ bàn phím (stdin) bất đồng bộ
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, RwLock}; // [MỚI] Kênh truyền lệnh (mpsc) và khóa đọc/ghi bất đồng bộ (RwLock)

const LISTEN_ADDR: &str = "127.0.0.1:18080";
const MASTER_API_KEY: &str = "super-secret-hub-key";
const MAX_HEADER_BYTES: usize = 8 * 1024;
const WS_GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";

const HEARTBEAT_INTERVAL_SECS: u64 = 10; // [MỚI] Chu kỳ Master gửi PING xuống Worker (10 giây)
const HEARTBEAT_TIMEOUT_SECS: u64 = 25;  // [MỚI] Quá 25 giây không thấy PONG/tín hiệu -> coi như Worker mất mạng

const OP_TEXT: u8 = 0x1;
const OP_BINARY: u8 = 0x2;
const OP_CLOSE: u8 = 0x8;
const OP_PING: u8 = 0x9;
const OP_PONG: u8 = 0xA;

// [MỚI] Bảng lưu các Worker đang online: Key = Worker ID, Value = Kênh đẩy Frame WebSocket xuống Worker đó
type WorkerRegistry = Arc<RwLock<HashMap<String, mpsc::UnboundedSender<Vec<u8>>>>>;
// [MỚI] Biến đếm toàn cục cấp tên mặc định (worker-1, worker-2...) nếu Client không gửi header X-Worker-ID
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
// KHỐI 2: WEBSOCKET HANDSHAKE & RFC 6455 FRAME CODEC (GIỮ NGUYÊN)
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

fn try_decode_frame(buf: &mut BytesMut) -> Result<Option<WsFrame>, &'static str> {
    if buf.len() < 2 {
        return Ok(None);
    }

    let b0 = buf[0];
    let b1 = buf[1];
    let opcode = b0 & 0x0F;
    let masked = (b1 & 0x80) != 0;
    let len_byte = b1 & 0x7F;

    if !masked {
        return Err("RFC 6455: Frame tu Client bat buoc phai co bit MASK = 1");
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

    let total_len = pos + 4 + payload_len;
    if buf.len() < total_len {
        return Ok(None);
    }

    let mask_key = [buf[pos], buf[pos + 1], buf[pos + 2], buf[pos + 3]];
    pos += 4;

    let mut payload = buf[pos..pos + payload_len].to_vec();
    for (i, byte) in payload.iter_mut().enumerate() {
        *byte ^= mask_key[i % 4];
    }

    buf.advance(total_len);
    Ok(Some(WsFrame { opcode, payload }))
}

fn encode_ws_frame(opcode: u8, payload: &[u8]) -> Vec<u8> {
    let mut frame = Vec::with_capacity(10 + payload.len());
    frame.push(0x80 | (opcode & 0x0F));

    let len = payload.len();
    if len <= 125 {
        frame.push(len as u8);
    } else if len <= 65535 {
        frame.push(126);
        frame.extend_from_slice(&(len as u16).to_be_bytes());
    } else {
        frame.push(127);
        frame.extend_from_slice(&(len as u64).to_be_bytes());
    }

    frame.extend_from_slice(payload);
    frame
}

// =========================================================================
// KHỐI 3 [CẬP NHẬT]: VÒNG LẶP WORKER VỚI `tokio::select!` & HEARTBEAT
// =========================================================================
async fn run_websocket_loop(
    mut stream: TcpStream,
    mut buf: BytesMut,
    peer: std::net::SocketAddr,
    worker_id: String,        // [MỚI] Tên định danh của Worker
    registry: WorkerRegistry, // [MỚI] Tham chiếu tới bảng quản lý chung của Master Hub
) {
    // [MỚI] Tạo kênh mpsc: Master CLI gửi frame vào `tx`, vòng lặp này nhận từ `rx` để ghi ra socket
    let (tx, mut rx) = mpsc::unbounded_channel::<Vec<u8>>();

    // [MỚI] Đăng ký Worker vào bảng quản lý chung
    registry.write().await.insert(worker_id.clone(), tx);
    println!("\n[HUB] (+) Worker '{}' da ket noi tu {}", worker_id, peer);

    // [MỚI] Bộ đếm thời gian bắn PING định kỳ và mốc thời gian gần nhất Worker còn phản hồi
    let mut ping_ticker = tokio::time::interval(Duration::from_secs(HEARTBEAT_INTERVAL_SECS));
    let mut last_seen = Instant::now();

    'ws_loop: loop {
        // Giải mã hết các frame đã có sẵn trong buffer
        loop {
            match try_decode_frame(&mut buf) {
                Ok(Some(frame)) => {
                    last_seen = Instant::now(); // [MỚI] Nhận được bất kỳ frame nào -> cập nhật mốc sống
                    match frame.opcode {
                        OP_TEXT => {
                            let text = String::from_utf8_lossy(&frame.payload);
                            println!("\n[Worker '{}'] {}", worker_id, text); // [MỚI] In kết quả/log Worker gửi về
                        }
                        OP_BINARY => {
                            println!("\n[Worker '{}'] [BINARY {} bytes]", worker_id, frame.payload.len());
                        }
                        OP_PING => {
                            let pong = encode_ws_frame(OP_PONG, &frame.payload);
                            if stream.write_all(&pong).await.is_err() {
                                break 'ws_loop;
                            }
                        }
                        OP_PONG => {
                            // [MỚI] Worker đã trả lời PONG -> last_seen đã được làm mới ở trên
                        }
                        OP_CLOSE => {
                            let close = encode_ws_frame(OP_CLOSE, &[]);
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

        // [MỚI] Chờ đồng thời 3 sự kiện trên cùng 1 task mà không cần tách thread
        tokio::select! {
            // Nhánh 1: Có dữ liệu mới từ Worker gửi lên qua TCP
            read_res = stream.read_buf(&mut buf) => {
                match read_res {
                    Ok(0) | Err(_) => break 'ws_loop, // Mất kết nối TCP -> thoát vòng lặp để dọn dẹp
                    Ok(_) => {}
                }
            }
            // Nhánh 2: Có lệnh từ Master CLI đẩy xuống qua kênh `rx`
            Some(out_frame) = rx.recv() => {
                if stream.write_all(&out_frame).await.is_err() {
                    break 'ws_loop;
                }
            }
            // Nhánh 3: Đến chu kỳ 10 giây -> kiểm tra timeout và gửi PING
            _ = ping_ticker.tick() => {
                if last_seen.elapsed() > Duration::from_secs(HEARTBEAT_TIMEOUT_SECS) {
                    println!("\n[HUB] [TIMEOUT] Worker '{}' khong phan hoi qua {}s -> ngat ket noi!", worker_id, HEARTBEAT_TIMEOUT_SECS);
                    break 'ws_loop;
                }
                let ping_frame = encode_ws_frame(OP_PING, b"hb"); // Gửi gói PING kiểm tra sống
                if stream.write_all(&ping_frame).await.is_err() {
                    break 'ws_loop;
                }
            }
        }
    }

    // [MỚI] Gỡ Worker khỏi bảng quản lý ngay khi ngắt kết nối
    registry.write().await.remove(&worker_id);
    println!("\n[HUB] (-) Worker '{}' da ngat ket noi.", worker_id);
}

// =========================================================================
// KHỐI 4 [MỚI]: BẢNG ĐIỀU KHIỂN MASTER CLI (CHẠY SONG SONG VỚI SERVER)
// =========================================================================
async fn run_master_cli(registry: WorkerRegistry) {
    let stdin = tokio::io::stdin();                // Mở luồng nhập chuẩn bất đồng bộ
    let mut reader = BufReader::new(stdin).lines(); // Đọc từng dòng lệnh người dùng gõ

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
            let map = registry.read().await;       // Lấy khóa đọc để liệt kê Worker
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
            // Tách `<worker_id>` và `<cmd>` theo khoảng trắng đầu tiên
            if let Some((target_id, cmd)) = rest.split_once(' ') {
                let map = registry.read().await;
                if let Some(tx) = map.get(target_id) {
                    let payload = format!("EXEC:{}", cmd.trim()); // Đóng gói lệnh theo tiền tố EXEC:
                    let frame = encode_ws_frame(OP_TEXT, payload.as_bytes());
                    let _ = tx.send(frame);        // Đẩy frame vào kênh của Worker mục tiêu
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
            let frame = encode_ws_frame(OP_TEXT, payload.as_bytes());
            let map = registry.read().await;
            for (id, tx) in map.iter() {           // Duyệt toàn bộ Worker đang online và gửi đồng loạt
                let _ = tx.send(frame.clone());
                println!("[CLI] Broadcast -> '{}': {}", id, payload);
            }
            continue;
        }

        println!("[CLI] Lenh khong hop le. Dung: list | send <id> <cmd> | broadcast <cmd>");
    }
}

// =========================================================================
// KHỐI 5: XỬ LÝ KẾT NỐI TCP & HANDSHAKE
// =========================================================================
async fn handle_connection(
    mut stream: TcpStream,
    peer: std::net::SocketAddr,
    registry: WorkerRegistry, // [MỚI] Truyền bảng quản lý Worker vào từng kết nối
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
                    let _ = send_http_response(&mut stream, 400, "Bad Request", "Missing WebSocket Upgrade headers\n").await;
                    return;
                }
            };

            // [MỚI] Lấy tên Worker từ header `X-Worker-ID`, nếu không có thì tự cấp `worker-1`, `worker-2`...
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

            run_websocket_loop(stream, buf, peer, worker_id, registry).await;
        }

        _ => {
            let _ = send_http_response(&mut stream, 404, "Not Found", "Not Found\n").await;
        }
    }
}

#[tokio::main]
async fn main() -> tokio::io::Result<()> {
    let listener = TcpListener::bind(LISTEN_ADDR).await?;
    let registry: WorkerRegistry = Arc::new(RwLock::new(HashMap::new())); // [MỚI] Khởi tạo bảng quản lý Worker rỗng

    println!("[rust-hub] Master Hub dang lang nghe tai ws://{}/ws", LISTEN_ADDR);

    // [MỚI] Chạy Master CLI trên một Tokio task riêng để không chặn vòng lặp accept()
    let cli_registry = Arc::clone(&registry);
    tokio::spawn(async move {
        run_master_cli(cli_registry).await;
    });

    loop {
        let (stream, peer) = listener.accept().await?;
        let reg = Arc::clone(&registry); // [MỚI] Nhân bản con trỏ Arc (tăng ref-count, không copy dữ liệu)
        tokio::spawn(async move {
            handle_connection(stream, peer, reg).await;
        });
    }
}

// Test nhanh Bước 3 trên 2 cửa sổ PowerShell:
// Cửa sổ 1 (Master Hub):

// PowerShell


// cargo run
// Cửa sổ 2 (Giả lập 1 Worker có tên win-pc-01 ngồi chờ nhận lệnh từ Master):

// PowerShell


// $ws = New-Object System.Net.WebSockets.ClientWebSocket
// $ws.Options.SetRequestHeader("X-API-Key", "super-secret-hub-key")
// $ws.Options.SetRequestHeader("X-Worker-ID", "win-pc-01")
// $ct = [System.Threading.CancellationToken]::None
// $ws.ConnectAsync([Uri]"ws://127.0.0.1:18080/ws", $ct).Wait()

// # Đứng chờ nhận lệnh từ Master Hub
// $buf = New-Object byte[] 1024
// $recv = New-Object System.ArraySegment[byte](,$buf)
// $res = $ws.ReceiveAsync($recv, $ct).GetAwaiter().GetResult()
// "Nhan tu Master: " + [System.Text.Encoding]::UTF8.GetString($buf, 0, $res.Count)
// Quay lại Cửa sổ 1 (Master Hub) gõ:

// Plaintext


// list
// send win-pc-01 whoami
// Cửa sổ 2 sẽ lập tức in ra Nhan tu Master: EXEC:whoami!

// Chạy thử xong báo mình để sang Bước 4 (Bước cuối của rust-hub): Tự viết Worker Agent thuần Rust (tự handshake Client, tự mask frame, tự reconnect khi rớt mạng, thực thi EXEC:<cmd> và gửi kết quả về Master)!

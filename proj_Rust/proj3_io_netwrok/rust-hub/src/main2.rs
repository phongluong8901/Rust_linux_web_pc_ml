// Sang Bước 2: WebSocket Handshake (101 Switching Protocols) & Bộ đóng/mở gói WebSocket Frame (RFC 6455).
// Ở bước này, sau khi xác thực X-API-Key thành công tại /ws, Server không đóng kết nối HTTP nữa mà nâng cấp trực tiếp TcpStream đó lên giao thức WebSocket 2 chiều:
// Bắt tay (Handshake): Ghép Sec-WebSocket-Key với chuỗi hằng số chuẩn RFC 6455 (258EAFA5-E914-47DA-95CA-C5AB0DC85B11), băm SHA-1, mã hóa Base64 rồi trả về mã 101 Switching Protocols.
// Giải mã Frame nhị phân (Bitwise): Tự bóc tách từng bit của gói tin WebSocket (FIN, Opcode, cờ MASK, độ dài payload 7-bit / 16-bit / 64-bit) và giải mã dữ liệu bằng phép XOR với 4 byte Masking-Key (Client $\rightarrow$ Server bắt buộc phải mask).
// Xử lý vòng lặp Frame: Phản hồi Text (echo), tự động trả lời Pong khi nhận Ping, và đóng kết nối sạch sẽ khi nhận Close.

use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _}; // [MỚI] Mã hóa Base64 cho header Sec-WebSocket-Accept
use bytes::{Buf, BytesMut}; // [MỚI] Thêm trait `Buf` để dùng hàm `.advance()` cắt bỏ byte đã đọc
use sha1::{Digest, Sha1}; // [MỚI] Thuật toán băm SHA-1 bắt buộc trong bước bắt tay RFC 6455
use std::collections::HashMap;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

const LISTEN_ADDR: &str = "127.0.0.1:18080";
const MASTER_API_KEY: &str = "super-secret-hub-key";
const MAX_HEADER_BYTES: usize = 8 * 1024;
const WS_GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11"; // [MỚI] Chuỗi hằng số cố định của chuẩn WebSocket (RFC 6455)

// [MỚI] Các mã Opcode (4 bit cuối của byte đầu tiên) quy định loại gói tin WebSocket
const OP_TEXT: u8 = 0x1;   // Gói tin văn bản UTF-8
const OP_BINARY: u8 = 0x2; // Gói tin dữ liệu nhị phân
const OP_CLOSE: u8 = 0x8;  // Gói tin yêu cầu đóng kết nối
const OP_PING: u8 = 0x9;   // Gói tin kiểm tra sống (Heartbeat Ping)
const OP_PONG: u8 = 0xA;   // Gói tin phản hồi sống (Heartbeat Pong)

// =========================================================================
// KHỐI 1: HTTP/1.1 PARSER (GIỮ NGUYÊN TỪ BƯỚC 1)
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
// KHỐI 2 [MỚI]: WEBSOCKET HANDSHAKE & RFC 6455 FRAME CODEC
// =========================================================================
struct WsFrame {
    opcode: u8,       // Loại frame (TEXT, BINARY, PING, PONG, CLOSE)
    payload: Vec<u8>, // Dữ liệu thực tế sau khi đã giải mã XOR (unmask)
}

// Tính giá trị Sec-WebSocket-Accept = Base64(SHA1(Sec-WebSocket-Key + WS_GUID))
fn compute_ws_accept(sec_key: &str) -> String {
    let mut hasher = Sha1::new();                  // Khởi tạo bộ băm SHA-1
    hasher.update(sec_key.trim().as_bytes());      // Nạp key ngẫu nhiên Client gửi lên
    hasher.update(WS_GUID.as_bytes());             // Nối tiếp chuỗi GUID chuẩn RFC 6455
    BASE64.encode(hasher.finalize())               // Lấy 20 byte kết quả băm rồi mã hóa sang Base64
}

// Giải mã 1 WebSocket Frame từ BytesMut (trả về Ok(None) nếu chưa nhận đủ byte từ TCP)
fn try_decode_frame(buf: &mut BytesMut) -> Result<Option<WsFrame>, &'static str> {
    if buf.len() < 2 {                             // Header tối thiểu của WebSocket là 2 byte
        return Ok(None);                           // Chưa đủ 2 byte -> đợi đọc thêm
    }

    let b0 = buf[0];                               // Byte 0: [FIN (1b) | RSV1-3 (3b) | Opcode (4b)]
    let b1 = buf[1];                               // Byte 1: [MASK (1b) | Payload Len (7b)]
    let opcode = b0 & 0x0F;                        // Lấy 4 bit thấp bằng mặt nạ 0x0F (0000_1111)
    let masked = (b1 & 0x80) != 0;                 // Kiểm tra bit cao nhất (0x80 = 1000_0000) xem có mask không
    let len_byte = b1 & 0x7F;                      // Lấy 7 bit thấp (0x7F = 0111_1111) làm độ dài ban đầu

    if !masked {                                   // Theo RFC 6455, Client gửi lên Server BẮT BUỘC phải mask
        return Err("RFC 6455: Frame tu Client bat buoc phai co bit MASK = 1");
    }

    // Xác định độ dài thật của Payload và vị trí byte bắt đầu của Masking-Key
    let (payload_len, mut pos) = if len_byte <= 125 {
        (len_byte as usize, 2)                     // Độ dài 0..125 nằm gọn trong 7 bit, Masking-Key bắt đầu ở byte 2
    } else if len_byte == 126 {
        if buf.len() < 4 {                         // Cần thêm 2 byte (u16) để đọc độ dài mở rộng
            return Ok(None);
        }
        let len = u16::from_be_bytes([buf[2], buf[3]]) as usize; // Đọc độ dài 16-bit Big-Endian
        (len, 4)                                   // Masking-Key bắt đầu ở byte 4
    } else {
        if buf.len() < 10 {                        // len_byte == 127 -> cần thêm 8 byte (u64)
            return Ok(None);
        }
        let len = u64::from_be_bytes([             // Đọc độ dài 64-bit Big-Endian
            buf[2], buf[3], buf[4], buf[5], buf[6], buf[7], buf[8], buf[9],
        ]) as usize;
        (len, 10)                                  // Masking-Key bắt đầu ở byte 10
    };

    let total_len = pos + 4 + payload_len;         // Tổng kích thước trọn gói = Header + 4 byte Masking-Key + Payload
    if buf.len() < total_len {                     // Nếu TCP chưa đẩy đủ toàn bộ gói tin
        return Ok(None);                           // Trả về None để vòng lặp ngoài đọc thêm dữ liệu
    }

    let mask_key = [buf[pos], buf[pos + 1], buf[pos + 2], buf[pos + 3]]; // Đọc 4 byte khóa mặt nạ
    pos += 4;                                      // Dịch con trỏ qua 4 byte khóa để trỏ tới đầu Payload

    let mut payload = buf[pos..pos + payload_len].to_vec(); // Sao chép phần payload đã bị mã hóa
    for (i, byte) in payload.iter_mut().enumerate() {
        *byte ^= mask_key[i % 4];                  // Giải mã từng byte bằng phép XOR xoay vòng với 4 byte mask_key
    }

    buf.advance(total_len);                        // Xóa gọn gói tin vừa xử lý khỏi đầu BytesMut (zero-copy)

    Ok(Some(WsFrame { opcode, payload }))          // Trả về Frame hoàn chỉnh
}

// Đóng gói 1 WebSocket Frame từ Server gửi xuống Client (Server -> Client KHÔNG đặt bit MASK)
fn encode_ws_frame(opcode: u8, payload: &[u8]) -> Vec<u8> {
    let mut frame = Vec::with_capacity(10 + payload.len()); // Cấp phát sẵn bộ nhớ tránh realloc
    frame.push(0x80 | (opcode & 0x0F));            // Byte 0: Bật bit FIN = 1 (0x80) ghép với 4 bit Opcode

    let len = payload.len();                       // Ghi độ dài Payload (bit MASK luôn = 0)
    if len <= 125 {
        frame.push(len as u8);                     // Gói nhỏ: ghi thẳng 1 byte độ dài
    } else if len <= 65535 {
        frame.push(126);                           // Báo hiệu độ dài 16-bit
        frame.extend_from_slice(&(len as u16).to_be_bytes()); // Ghi tiếp 2 byte Big-Endian
    } else {
        frame.push(127);                           // Báo hiệu độ dài 64-bit
        frame.extend_from_slice(&(len as u64).to_be_bytes()); // Ghi tiếp 8 byte Big-Endian
    }

    frame.extend_from_slice(payload);              // Nối dữ liệu gốc vào cuối frame
    frame
}

// =========================================================================
// KHỐI 3 [MỚI]: VÒNG LẶP WEBSOCKET SAU KHI NÂNG CẤP THÀNH CÔNG
// =========================================================================
async fn run_websocket_loop(
    mut stream: TcpStream,                         // Kết nối TCP đã nâng cấp
    mut buf: BytesMut,                             // Buffer có thể chứa sẵn byte WebSocket gửi kèm ngay sau HTTP header
    peer: std::net::SocketAddr,
) {
    println!("[{}] [WS OPEN] Da nang cap thanh cong len WebSocket!", peer);

    loop {
        // Vòng lặp trong: giải mã hết các frame đã nằm sẵn trong `buf` (trường hợp 1 gói TCP chứa nhiều frame)
        loop {
            match try_decode_frame(&mut buf) {
                Ok(Some(frame)) => match frame.opcode {
                    OP_TEXT => {
                        let text = String::from_utf8_lossy(&frame.payload); // Chuyển payload sang chuỗi UTF-8
                        println!("[{}] [WS TEXT] {}", peer, text);
                        let reply = format!("HUB_ACK: {}", text);           // Tạo nội dung phản hồi
                        let out = encode_ws_frame(OP_TEXT, reply.as_bytes()); // Đóng gói thành Text Frame
                        if stream.write_all(&out).await.is_err() {          // Gửi ngược xuống Client
                            return;
                        }
                    }
                    OP_BINARY => {
                        println!("[{}] [WS BINARY] {} bytes", peer, frame.payload.len());
                    }
                    OP_PING => {
                        println!("[{}] [WS PING] -> Tra loi PONG", peer);
                        let pong = encode_ws_frame(OP_PONG, &frame.payload); // Chuẩn RFC 6455: PONG phải trả lại đúng payload của PING
                        if stream.write_all(&pong).await.is_err() {
                            return;
                        }
                    }
                    OP_PONG => {
                        println!("[{}] [WS PONG]", peer);                   // Nhận phản hồi Heartbeat từ Client
                    }
                    OP_CLOSE => {
                        println!("[{}] [WS CLOSE] Client dong ket noi.", peer);
                        let close = encode_ws_frame(OP_CLOSE, &[]);         // Gửi lại Close Frame xác nhận đóng kết nối sạch sẽ
                        let _ = stream.write_all(&close).await;
                        return;
                    }
                    other => {
                        println!("[{}] [WS OPCODE 0x{:X}] Bo qua.", peer, other);
                    }
                },
                Ok(None) => break,                 // Chưa đủ byte cho frame tiếp theo -> thoát vòng lặp trong để đọc socket
                Err(e) => {
                    eprintln!("[{}] [WS ERROR] {}", peer, e); // Frame sai chuẩn -> đóng kết nối ngay
                    return;
                }
            }
        }

        // Vòng lặp ngoài: chờ đọc thêm dữ liệu từ mạng đổ vào cuối `buf`
        match stream.read_buf(&mut buf).await {
            Ok(0) => {                             // Client ngắt kết nối TCP đột ngột (EOF)
                println!("[{}] [WS EOF] Mat ket noi TCP.", peer);
                return;
            }
            Ok(_) => {}                            // Có thêm byte mới -> quay lên đầu vòng lặp để giải mã tiếp
            Err(e) => {
                eprintln!("[{}] [WS IO ERR] {}", peer, e);
                return;
            }
        }
    }
}

// =========================================================================
// KHỐI 4: XỬ LÝ KẾT NỐI TCP & BẮT TAY NÂNG CẤP WEBSOCKET
// =========================================================================
async fn handle_connection(mut stream: TcpStream, peer: std::net::SocketAddr) {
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

    // [MỚI] Bỏ qua phần HTTP Header + 4 byte "\r\n\r\n", giữ lại phần dư (nếu Client gửi frame WS ngay sau đó)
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

            // [MỚI] Kiểm tra header `Upgrade: websocket` (không phân biệt hoa/thường)
            let is_ws = req
                .headers
                .get("upgrade")
                .map(|v| v.eq_ignore_ascii_case("websocket"))
                .unwrap_or(false);
            // [MỚI] Lấy `Sec-WebSocket-Key` bắt buộc phải có khi nâng cấp kết nối
            let sec_key = match req.headers.get("sec-websocket-key") {
                Some(k) if is_ws => k,
                _ => {
                    let _ = send_http_response(&mut stream, 400, "Bad Request", "Missing WebSocket Upgrade headers\n").await;
                    return;
                }
            };

            // [MỚI] Tính mã xác nhận và gửi phản hồi 101 Switching Protocols để hoàn tất Handshake
            let accept = compute_ws_accept(sec_key);
            let handshake = format!(
                "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {}\r\n\r\n",
                accept
            );
            if stream.write_all(handshake.as_bytes()).await.is_err() { // Gửi phản hồi 101 xuống Client
                return;
            }

            // [MỚI] Chuyển quyền kiểm soát TcpStream sang vòng lặp WebSocket 2 chiều
            run_websocket_loop(stream, buf, peer).await;
        }

        _ => {
            let _ = send_http_response(&mut stream, 404, "Not Found", "Not Found\n").await;
        }
    }
}

#[tokio::main]
async fn main() -> tokio::io::Result<()> {
    let listener = TcpListener::bind(LISTEN_ADDR).await?;
    println!("[rust-hub] Raw HTTP/1.1 + WebSocket Server dang lang nghe tai ws://{}/ws\n", LISTEN_ADDR);

    loop {
        let (stream, peer) = listener.accept().await?;
        tokio::spawn(async move {
            handle_connection(stream, peer).await;
        });
    }
}

// Chạy thử Bước 2 bằng chính PowerShell (không cần cài thêm tool)Cửa sổ 1: Chạy Server:PowerShellcargo run
// Cửa sổ 2: Dùng ClientWebSocket có sẵn trong .NET/PowerShell để bắt tay, gửi tin nhắn và nhận HUB_ACK:PowerShell$ws = New-Object System.Net.WebSockets.ClientWebSocket
// $ws.Options.SetRequestHeader("X-API-Key", "super-secret-hub-key")
// $ct = [System.Threading.CancellationToken]::None
// $ws.ConnectAsync([Uri]"ws://127.0.0.1:18080/ws", $ct).Wait()

// # Gửi 1 Text Frame
// $bytes = [System.Text.Encoding]::UTF8.GetBytes("Hello tu PowerShell WebSocket!")
// $seg = New-Object System.ArraySegment[byte](,$bytes)
// $ws.SendAsync($seg, [System.Net.WebSockets.WebSocketMessageType]::Text, $true, $ct).Wait()

// # Đọc Frame phản hồi từ Rust Server
// $buf = New-Object byte[] 1024
// $recv = New-Object System.ArraySegment[byte](,$buf)
// $res = $ws.ReceiveAsync($recv, $ct).GetAwaiter().GetResult()
// [System.Text.Encoding]::UTF8.GetString($buf, 0, $res.Count)

// # Đóng kết nối chuẩn (gửi Close Frame)
// $ws.CloseAsync([System.Net.WebSockets.WebSocketCloseStatus]::NormalClosure, "Bye", $ct).Wait()
// Nếu cửa sổ 2 in ra HUB_ACK: Hello tu PowerShell WebSocket! và cửa sổ 1 hiện đủ [WS OPEN] $\rightarrow$ [WS TEXT] $\rightarrow$ [WS CLOSE] là bộ parse WebSocket thủ công của bạn đã chuẩn RFC 6455. Chạy xong báo mình để sang Bước 3: Master Hub quản lý nhiều Worker + Ping/Pong Heartbeat + CLI gửi lệnh exec_task!

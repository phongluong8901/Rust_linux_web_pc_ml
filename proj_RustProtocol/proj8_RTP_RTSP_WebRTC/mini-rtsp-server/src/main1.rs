use std::collections::HashMap; // Lưu các Header của 1 gói tin RTSP (CSeq, Transport, Session...)
use std::env; // Đọc tham số dòng lệnh (server / client)
use std::error::Error; // Kiểu lỗi tổng quát Box<dyn Error>
use std::net::SocketAddr; // Địa chỉ TCP lắng nghe RTSP
use std::sync::atomic::{AtomicU64, Ordering}; // Sinh Session ID duy nhất cho từng phiên xem
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader}; // Đọc/ghi giao thức văn bản RTSP (giống HTTP/1.1)
use tokio::net::{TcpListener, TcpStream}; // Socket TCP cho kênh điều khiển RTSP

static NEXT_SESSION_ID: AtomicU64 = AtomicU64::new(100001);

// Cấu trúc đại diện cho 1 yêu cầu RTSP nhận từ Client (VLC / FFmpeg / CLI)
#[derive(Debug)]
struct RtspRequest {
    method: String,                  // OPTIONS, DESCRIBE, SETUP, PLAY, TEARDOWN
    url: String,                     // vd: rtsp://127.0.0.1:8554/live
    headers: HashMap<String, String>, // Key viết thường để tra cứu không phân biệt hoa/thường
}

// Đọc 1 gói tin RTSP hoàn chỉnh từ luồng TCP (kết thúc bằng dòng trống "\r\n")
async fn read_rtsp_request(
    reader: &mut BufReader<tokio::net::tcp::ReadHalf<'_>>,
) -> Result<Option<RtspRequest>, Box<dyn Error + Send + Sync>> {
    let mut request_line = String::new();
    let n = reader.read_line(&mut request_line).await?;
    if n == 0 {
        return Ok(None); // Client đã đóng kết nối TCP
    }

    let parts: Vec<&str> = request_line.trim().split_whitespace().collect();
    if parts.len() < 2 {
        return Err(format!("Dong RTSP khong hop le: {}", request_line.trim()).into());
    }

    let mut headers = HashMap::new();
    loop {
        let mut line = String::new();
        let bytes = reader.read_line(&mut line).await?;
        if bytes == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }

    Ok(Some(RtspRequest {
        method: parts[0].to_string(),
        url: parts[1].to_string(),
        headers,
    }))
}

// Tách cặp cổng UDP `client_port=50000-50001` từ Header `Transport` của lệnh SETUP
fn parse_client_rtp_port(transport: &str) -> Option<(u16, u16)> {
    for part in transport.split(';') {
        if let Some(ports) = part.trim().strip_prefix("client_port=") {
            if let Some((rtp, rtcp)) = ports.split_once('-') {
                return Some((rtp.parse().ok()?, rtcp.parse().ok()?));
            }
            let rtp: u16 = ports.parse().ok()?;
            return Some((rtp, rtp + 1));
        }
    }
    None
}

// Tạo nội dung SDP (Session Description Protocol - RFC 4566) mô tả luồng video MJPEG (PT = 26)
fn build_sdp(server_ip: &str) -> String {
    format!(
        "v=0\r\n\
         o=- 0 0 IN IP4 {server_ip}\r\n\
         s=Rust Mini RTSP Camera\r\n\
         c=IN IP4 {server_ip}\r\n\
         t=0 0\r\n\
         m=video 0 RTP/AVP 26\r\n\
         a=rtpmap:26 JPEG/90000\r\n\
         a=control:track0\r\n"
    )
}

// Xử lý toàn bộ phiên kết nối RTSP của 1 Client
async fn handle_rtsp_client(mut stream: TcpStream) -> Result<(), Box<dyn Error + Send + Sync>> {
    let peer = stream.peer_addr()?;
    let local_ip = stream.local_addr()?.ip().to_string();
    let session_id = NEXT_SESSION_ID.fetch_add(1, Ordering::Relaxed);
    let mut client_rtp_port: Option<u16> = None;
    let mut is_playing = false;

    println!("[RTSP SERVER] Ket noi moi tu {peer} (Session={session_id})");

    let (read_half, mut write_half) = stream.split();
    let mut reader = BufReader::new(read_half);

    while let Some(req) = read_rtsp_request(&mut reader).await? {
        let cseq = req.headers.get("cseq").cloned().unwrap_or_else(|| "1".to_string());
        println!("[RTSP <- {peer}] {} {} (CSeq={cseq})", req.method, req.url);

        let response = match req.method.as_str() {
            // 1. OPTIONS: Khai báo các lệnh RTSP mà Server hỗ trợ
            "OPTIONS" => format!(
                "RTSP/1.0 200 OK\r\n\
                 CSeq: {cseq}\r\n\
                 Public: OPTIONS, DESCRIBE, SETUP, PLAY, TEARDOWN\r\n\r\n"
            ),

            // 2. DESCRIBE: Trả về mô tả SDP cho biết luồng video dùng codec nào (JPEG/90000, PT=26)
            "DESCRIBE" => {
                let sdp = build_sdp(&local_ip);
                format!(
                    "RTSP/1.0 200 OK\r\n\
                     CSeq: {cseq}\r\n\
                     Content-Base: {}/\r\n\
                     Content-Type: application/sdp\r\n\
                     Content-Length: {}\r\n\r\n\
                     {sdp}",
                    req.url.trim_end_matches('/'),
                    sdp.len()
                )
            }

            // 3. SETUP: Đàm phán giao thức truyền tải UDP và ghi nhận cổng RTP của Client
            "SETUP" => {
                let transport = req.headers.get("transport").map(String::as_str).unwrap_or("");
                if let Some((rtp_port, rtcp_port)) = parse_client_rtp_port(transport) {
                    client_rtp_port = Some(rtp_port);
                    println!("[RTSP SETUP] Session={session_id} -> Client UDP RTP={rtp_port}, RTCP={rtcp_port}");
                    format!(
                        "RTSP/1.0 200 OK\r\n\
                         CSeq: {cseq}\r\n\
                         Transport: RTP/AVP;unicast;client_port={rtp_port}-{rtcp_port};server_port=55000-55001\r\n\
                         Session: {session_id}\r\n\r\n"
                    )
                } else {
                    format!(
                        "RTSP/1.0 461 Unsupported Transport\r\n\
                         CSeq: {cseq}\r\n\r\n"
                    )
                }
            }

            // 4. PLAY: Bắt đầu phát luồng RTP (ở Bước 2 sẽ spawn task bắn gói RTP/MJPEG tại đây)
            "PLAY" => {
                is_playing = true;
                println!(
                    "[RTSP PLAY] Session={session_id} BAT DAU PHAT toi {}:{}!",
                    peer.ip(),
                    client_rtp_port.unwrap_or(0)
                );
                format!(
                    "RTSP/1.0 200 OK\r\n\
                     CSeq: {cseq}\r\n\
                     Range: npt=0.000-\r\n\
                     Session: {session_id}\r\n\r\n"
                )
            }

            // 5. TEARDOWN: Dừng phát và giải phóng phiên
            "TEARDOWN" => {
                is_playing = false;
                println!("[RTSP TEARDOWN] Session={session_id} da dung phat.");
                let resp = format!(
                    "RTSP/1.0 200 OK\r\n\
                     CSeq: {cseq}\r\n\
                     Session: {session_id}\r\n\r\n"
                );
                write_half.write_all(resp.as_bytes()).await?;
                write_half.flush().await?;
                break;
            }

            _ => format!("RTSP/1.0 405 Method Not Allowed\r\nCSeq: {cseq}\r\n\r\n"),
        };

        write_half.write_all(response.as_bytes()).await?;
        write_half.flush().await?;
    }

    let _ = is_playing;
    println!("[RTSP CLOSED] Ngat ket noi voi {peer} (Session={session_id})");
    Ok(())
}

async fn run_server(addr: SocketAddr) -> Result<(), Box<dyn Error>> {
    let listener = TcpListener::bind(addr).await?;
    println!("[MINI-RTSP SERVER] Dang lang nghe tai rtsp://{addr}/live\n");

    loop {
        let (stream, _) = listener.accept().await?;
        tokio::spawn(async move {
            if let Err(e) = handle_rtsp_client(stream).await {
                eprintln!("[RTSP ERR] {e}");
            }
        });
    }
}

// Client test tích hợp: chạy trọn vẹn 5 bước OPTIONS -> DESCRIBE -> SETUP -> PLAY -> TEARDOWN
async fn run_test_client(addr: SocketAddr) -> Result<(), Box<dyn Error>> {
    let mut stream = TcpStream::connect(addr).await?;
    let url = format!("rtsp://{addr}/live");
    let steps = [
        format!("OPTIONS {url} RTSP/1.0\r\nCSeq: 1\r\n\r\n"),
        format!("DESCRIBE {url} RTSP/1.0\r\nCSeq: 2\r\nAccept: application/sdp\r\n\r\n"),
        format!("SETUP {url}/track0 RTSP/1.0\r\nCSeq: 3\r\nTransport: RTP/AVP;unicast;client_port=50000-50001\r\n\r\n"),
        format!("PLAY {url} RTSP/1.0\r\nCSeq: 4\r\nSession: 100001\r\n\r\n"),
        format!("TEARDOWN {url} RTSP/1.0\r\nCSeq: 5\r\nSession: 100001\r\n\r\n"),
    ];

    let mut buf = [0u8; 2048];
    for req in steps {
        println!(">>> GUI:\n{}", req.trim());
        stream.write_all(req.as_bytes()).await?;
        let n = tokio::io::AsyncReadExt::read(&mut stream, &mut buf).await?;
        println!("<<< NHAN:\n{}\n", String::from_utf8_lossy(&buf[..n]).trim());
    }
    Ok(())
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = env::args().skip(1).collect();
    let mode = args.first().map(String::as_str).unwrap_or("server");
    let addr: SocketAddr = args
        .get(1)
        .map(String::as_str)
        .unwrap_or("127.0.0.1:8554")
        .parse()?;

    match mode {
        "server" => run_server(addr).await?,
        "client" => run_test_client(addr).await?,
        _ => {
            println!("Cach dung:");
            println!("  1) RTSP Server : cargo run -- server [127.0.0.1:8554]");
            println!("  2) Test Client : cargo run -- client [127.0.0.1:8554]");
        }
    }
    Ok(())
}

// 4. Chạy và kiểm tra trên 2 cửa sổ PowerShell
// Terminal 1 (Chạy Mini RTSP Server trên cổng 8554):
// cargo run -- server
// Terminal 2 (Chạy Client test trọn vẹn 5 bước RTSP):
// cargo run -- client

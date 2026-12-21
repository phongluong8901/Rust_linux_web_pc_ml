use chrono::Utc;
use serde::Serialize;
use std::error::Error;
use std::fs::OpenOptions;
use std::io::Write;
use std::net::SocketAddr;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::timeout;

const LOG_FILE: &str = "honeypot_events.jsonl";
const IO_TIMEOUT: Duration = Duration::from_secs(15);

// Cấu trúc bản ghi telemetry chuẩn JSONL cho mọi dịch vụ bẫy
#[derive(Serialize)]
struct HoneypotEvent {
    timestamp: String,
    service: &'static str,
    src_ip: String,
    src_port: u16,
    event_type: &'static str,
    username: Option<String>,
    password: Option<String>,
    payload: String,
}

fn log_event(ev: &HoneypotEvent) {
    println!(
        "[HONEYPOT][{}][{}] {}:{} | user={} pass={} | {}",
        ev.service,
        ev.event_type,
        ev.src_ip,
        ev.src_port,
        ev.username.as_deref().unwrap_or("-"),
        ev.password.as_deref().unwrap_or("-"),
        ev.payload
    );

    if let Ok(mut file) = OpenOptions::new()
        .create(true)
        .append(true)
        .open(LOG_FILE)
    {
        if let Ok(line) = serde_json::to_string(ev) {
            let _ = writeln!(file, "{line}");
        }
    }
}

// Làm sạch ký tự điều khiển và cắt gọn payload quá dài trước khi ghi log
fn sanitize(s: &str, max_len: usize) -> String {
    let cleaned: String = s
        .chars()
        .filter(|c| !c.is_control() || *c == ' ')
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.len() > max_len {
        format!("{}...", &trimmed[..max_len])
    } else {
        trimmed.to_string()
    }
}

// =========================================================================
// 1. BẪY SSH (TCP/12222): Gửi banner OpenSSH giả và thu thập chuỗi client version
// =========================================================================
async fn handle_ssh(mut stream: TcpStream, peer: SocketAddr) {
    // Gửi banner OpenSSH phổ biến để dụ bot/scanner gửi nhận diện của nó
    let _ = stream
        .write_all(b"SSH-2.0-OpenSSH_8.9p1 Ubuntu-3ubuntu0.6\r\n")
        .await;

    let mut buf = [0u8; 512];
    let client_banner = match timeout(IO_TIMEOUT, stream.read(&mut buf)).await {
        Ok(Ok(n)) if n > 0 => sanitize(&String::from_utf8_lossy(&buf[..n]), 200),
        _ => "(no-banner)".to_string(),
    };

    log_event(&HoneypotEvent {
        timestamp: Utc::now().to_rfc3339(),
        service: "ssh",
        src_ip: peer.ip().to_string(),
        src_port: peer.port(),
        event_type: "ssh_probe",
        username: None,
        password: None,
        payload: format!("client_banner='{client_banner}'"),
    });

    // Đóng kết nối nhẹ nhàng, không thực hiện trao đổi khóa hay mở shell
    let _ = stream.shutdown().await;
}

// =========================================================================
// 2. BẪY TELNET (TCP/12323): Giả lập hộp thoại login/password (tối đa 3 lần thử)
// =========================================================================
async fn handle_telnet(stream: TcpStream, peer: SocketAddr) {
    let (read_half, mut write_half) = stream.into_split();
    let mut reader = BufReader::new(read_half);

    let _ = write_half
        .write_all(b"\r\nUbuntu 22.04.4 LTS (ttyS0)\r\n\r\n")
        .await;

    for attempt in 1..=3 {
        if write_half.write_all(b"login: ").await.is_err() {
            break;
        }
        let mut user_line = String::new();
        let Ok(Ok(n)) = timeout(IO_TIMEOUT, reader.read_line(&mut user_line)).await else {
            break;
        };
        if n == 0 {
            break;
        }

        if write_half.write_all(b"Password: ").await.is_err() {
            break;
        }
        let mut pass_line = String::new();
        let Ok(Ok(n)) = timeout(IO_TIMEOUT, reader.read_line(&mut pass_line)).await else {
            break;
        };
        if n == 0 {
            break;
        }

        let username = sanitize(&user_line, 64);
        let password = sanitize(&pass_line, 64);

        log_event(&HoneypotEvent {
            timestamp: Utc::now().to_rfc3339(),
            service: "telnet",
            src_ip: peer.ip().to_string(),
            src_port: peer.port(),
            event_type: "credential_attempt",
            username: Some(username),
            password: Some(password),
            payload: format!("attempt={attempt}/3"),
        });

        // Luôn từ chối đăng nhập, tuyệt đối không cấp shell
        let _ = write_half.write_all(b"\r\nLogin incorrect\r\n").await;
    }

    let _ = write_half.shutdown().await;
}

// =========================================================================
// 3. BẪY HTTP (TCP/18081): Giả lập trang quản trị / thu thập payload quét web
// =========================================================================
async fn handle_http(mut stream: TcpStream, peer: SocketAddr) {
    let mut buf = vec![0u8; 4096];
    let n = match timeout(IO_TIMEOUT, stream.read(&mut buf)).await {
        Ok(Ok(n)) if n > 0 => n,
        _ => return,
    };

    let raw = String::from_utf8_lossy(&buf[..n]);
    let request_line = raw.lines().next().unwrap_or("").trim();
    let user_agent = raw
        .lines()
        .find(|l| l.to_ascii_lowercase().starts_with("user-agent:"))
        .map(|l| l.split_once(':').map(|(_, v)| v.trim()).unwrap_or(""))
        .unwrap_or("-");
    let body = raw
        .split_once("\r\n\r\n")
        .map(|(_, b)| sanitize(b, 200))
        .unwrap_or_default();

    let payload = if body.is_empty() {
        format!("req='{request_line}' | ua='{}'", sanitize(user_agent, 100))
    } else {
        format!(
            "req='{request_line}' | ua='{}' | body='{body}'",
            sanitize(user_agent, 100)
        )
    };

    log_event(&HoneypotEvent {
        timestamp: Utc::now().to_rfc3339(),
        service: "http",
        src_ip: peer.ip().to_string(),
        src_port: peer.port(),
        event_type: "http_probe",
        username: None,
        password: None,
        payload,
    });

    // Trả về trang đăng nhập giả (giả mạo Apache/PHP) để thu hút bot gửi tiếp credential
    let fake_html = "<html><head><title>Admin Login</title></head><body><h2>Router Admin Portal</h2><form method='POST' action='/login'><input name='user'/><input name='pass' type='password'/><button>Login</button></form></body></html>";
    let resp = format!(
        "HTTP/1.1 200 OK\r\nServer: Apache/2.4.49 (Unix)\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{fake_html}",
        fake_html.len()
    );
    let _ = stream.write_all(resp.as_bytes()).await;
    let _ = stream.shutdown().await;
}

// =========================================================================
// CHẠY SONG SONG CẢ 3 LISTENER TRÊN CÙNG RUNTIME TOKIO
// =========================================================================
async fn run_listener<F, Fut>(name: &'static str, addr: &str, handler: F) -> Result<(), Box<dyn Error>>
where
    F: Fn(TcpStream, SocketAddr) -> Fut + Send + Sync + 'static,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    let listener = TcpListener::bind(addr).await?;
    println!("  [READY] {name:<6} honeypot dang lang nghe tai {addr}");
    loop {
        let (stream, peer) = listener.accept().await?;
        let fut = handler(stream, peer);
        tokio::spawn(fut);
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    println!("[LOW-INTERACTION HONEYPOT] Dang khoi dong 3 dich vu bay (log -> {LOG_FILE})...");
    println!("  Nhan Ctrl+C de dung.\n");

    let ssh_task = run_listener("SSH", "127.0.0.1:12222", handle_ssh);
    let telnet_task = run_listener("TELNET", "127.0.0.1:12323", handle_telnet);
    let http_task = run_listener("HTTP", "127.0.0.1:18081", handle_http);

    // Chạy đồng thời cả 3 bẫy; thoát nếu một trong ba gặp lỗi bind cổng
    tokio::try_join!(ssh_task, telnet_task, http_task)?;
    Ok(())
}


// 4. Chạy và kiểm chứng trên 2 cửa sổ PowerShell
// Terminal 1 (Khởi động cả 3 bẫy SSH / Telnet / HTTP):
// cargo run
// Terminal 2 (Giả lập bot quét vào cả 3 cổng bẫy):
// # 1. Thử quét HTTP (giả lập bot dò .env và brute-force POST /login)
// curl.exe -s "http://127.0.0.1:18081/.env" -A "sqlmap/1.8"
// curl.exe -s -X POST "http://127.0.0.1:18081/login" -d "user=admin&pass=123456"

// # 2. Thử kết nối SSH vào cổng bẫy 12222 (bấm Ctrl+C nếu chờ)
// ssh -p 12222 root@127.0.0.1

// # 3. Giả lập bot brute-force Telnet vào cổng 12323 bằng PowerShell TCPClient
// $c = New-Object System.Net.Sockets.TcpClient("127.0.0.1", 12323)
// $w = New-Object System.IO.StreamWriter($c.GetStream()); $w.AutoFlush = $true
// $w.WriteLine("root"); Start-Sleep -Milliseconds 100
// $w.WriteLine("toor123"); Start-Sleep -Milliseconds 100
// $c.Close()

// # 4. Xem toàn bộ dữ liệu telemetry đã thu thập
// Get-Content honeypot_events.jsonl
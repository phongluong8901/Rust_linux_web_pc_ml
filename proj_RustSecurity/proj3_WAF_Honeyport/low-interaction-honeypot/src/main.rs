// Sang Bước 2 (bước cuối của low-interaction-honeypot & khép lại Nhóm 3): bổ sung 2 tính năng thực chiến (không cần sửa Cargo.toml):

// Chế độ Tarpit (--tarpit): Cố tình làm chậm phản hồi (trễ 2 giây mỗi lượt nhập Telnet, gửi từng byte banner SSH chậm rãi và giữ kết nối HTTP) để kìm chân, làm cạn kiệt tài nguyên của bot quét tự động.
// Lệnh report (Threat Intelligence): Đọc toàn bộ honeypot_events.jsonl và thống kê Top IP tấn công, phân bổ theo dịch vụ, Top cặp username:password bị dò và Top đường dẫn HTTP bị quét.


use chrono::Utc;
use serde::{Deserialize, Serialize}; // [M] Thêm Deserialize để đọc lại honeypot_events.jsonl
use std::collections::HashMap; // [M] Đếm tần suất cho báo cáo Threat Intelligence
use std::env;
use std::error::Error;
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader as StdBufReader, Write};
use std::net::SocketAddr;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::{sleep, timeout};

const LOG_FILE: &str = "honeypot_events.jsonl";
const IO_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Serialize, Deserialize)]
struct HoneypotEvent {
    timestamp: String,
    service: String,
    src_ip: String,
    src_port: u16,
    event_type: String,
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
// 1. BẪY SSH (TCP/12222) + [M] TARPIT (Gửi banner chậm từng mẩu để giữ chân bot)
// =========================================================================
async fn handle_ssh(mut stream: TcpStream, peer: SocketAddr, tarpit: bool) {
    let banner = b"SSH-2.0-OpenSSH_8.9p1 Ubuntu-3ubuntu0.6\r\n";
    if tarpit {
        // Gửi từng cụm 4 byte, mỗi cụm nghỉ 250ms -> kìm chân scanner
        for chunk in banner.chunks(4) {
            if stream.write_all(chunk).await.is_err() {
                return;
            }
            sleep(Duration::from_millis(250)).await;
        }
    } else {
        let _ = stream.write_all(banner).await;
    }

    let mut buf = [0u8; 512];
    let client_banner = match timeout(IO_TIMEOUT, stream.read(&mut buf)).await {
        Ok(Ok(n)) if n > 0 => sanitize(&String::from_utf8_lossy(&buf[..n]), 200),
        _ => "(no-banner)".to_string(),
    };

    log_event(&HoneypotEvent {
        timestamp: Utc::now().to_rfc3339(),
        service: "ssh".to_string(),
        src_ip: peer.ip().to_string(),
        src_port: peer.port(),
        event_type: "ssh_probe".to_string(),
        username: None,
        password: None,
        payload: format!("client_banner='{client_banner}'"),
    });

    if tarpit {
        sleep(Duration::from_secs(2)).await;
    }
    let _ = stream.shutdown().await;
}

// =========================================================================
// 2. BẪY TELNET (TCP/12323) + [M] TARPIT (Trễ 2s mỗi lần báo Login incorrect)
// =========================================================================
async fn handle_telnet(stream: TcpStream, peer: SocketAddr, tarpit: bool) {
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
            service: "telnet".to_string(),
            src_ip: peer.ip().to_string(),
            src_port: peer.port(),
            event_type: "credential_attempt".to_string(),
            username: Some(username),
            password: Some(password),
            payload: format!("attempt={attempt}/3"),
        });

        if tarpit {
            sleep(Duration::from_secs(2)).await;
        }
        let _ = write_half.write_all(b"\r\nLogin incorrect\r\n").await;
    }

    let _ = write_half.shutdown().await;
}

// =========================================================================
// 3. BẪY HTTP (TCP/18081) + [M] TARPIT
// =========================================================================
async fn handle_http(mut stream: TcpStream, peer: SocketAddr, tarpit: bool) {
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
        service: "http".to_string(),
        src_ip: peer.ip().to_string(),
        src_port: peer.port(),
        event_type: "http_probe".to_string(),
        username: None,
        password: None,
        payload,
    });

    if tarpit {
        sleep(Duration::from_secs(2)).await;
    }

    let fake_html = "<html><head><title>Admin Login</title></head><body><h2>Router Admin Portal</h2><form method='POST' action='/login'><input name='user'/><input name='pass' type='password'/><button>Login</button></form></body></html>";
    let resp = format!(
        "HTTP/1.1 200 OK\r\nServer: Apache/2.4.49 (Unix)\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{fake_html}",
        fake_html.len()
    );
    let _ = stream.write_all(resp.as_bytes()).await;
    let _ = stream.shutdown().await;
}

// =========================================================================
// 4. [M] LỆNH REPORT: PHÂN TÍCH THREAT INTELLIGENCE TỪ HONEYPOT_EVENTS.JSONL
// =========================================================================
fn print_top(title: &str, map: &HashMap<String, usize>, limit: usize) {
    println!("\n{title}:");
    if map.is_empty() {
        println!("  (Chua co du lieu)");
        return;
    }
    let mut items: Vec<(&String, &usize)> = map.iter().collect();
    items.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
    for (k, count) in items.into_iter().take(limit) {
        println!("  {count:>4}x  {k}");
    }
}

fn cmd_report() -> Result<(), Box<dyn Error>> {
    let file = File::open(LOG_FILE)
        .map_err(|_| format!("Chua co tep '{LOG_FILE}'. Hay chay honeypot truoc."))?;
    let reader = StdBufReader::new(file);

    let mut total = 0usize;
    let mut by_ip: HashMap<String, usize> = HashMap::new();
    let mut by_service: HashMap<String, usize> = HashMap::new();
    let mut by_cred: HashMap<String, usize> = HashMap::new();
    let mut by_http_req: HashMap<String, usize> = HashMap::new();

    for line in reader.lines() {
        let Ok(line) = line else {
            continue;
        };
        let Ok(ev) = serde_json::from_str::<HoneypotEvent>(&line) else {
            continue;
        };
        total += 1;
        *by_ip.entry(ev.src_ip).or_insert(0) += 1;
        *by_service.entry(ev.service.clone()).or_insert(0) += 1;

        if let (Some(u), Some(p)) = (ev.username, ev.password) {
            *by_cred.entry(format!("{u}:{p}")).or_insert(0) += 1;
        }
        if ev.service == "http" {
            if let Some(rest) = ev.payload.strip_prefix("req='") {
                if let Some((req_line, _)) = rest.split_once('\'') {
                    *by_http_req.entry(req_line.to_string()).or_insert(0) += 1;
                }
            }
        }
    }

    println!("========== HONEYPOT THREAT INTELLIGENCE REPORT ==========");
    println!("Nguon log   : {LOG_FILE}");
    println!("Tong su kien: {total}");
    print_top("1) Phan bo theo dich vu", &by_service, 5);
    print_top("2) Top IP tham do / tan cong", &by_ip, 10);
    print_top("3) Top cap tai khoan/mat khau bi do (Telnet)", &by_cred, 10);
    print_top("4) Top duong dan HTTP bi quet", &by_http_req, 10);
    println!("\n=========================================================");
    Ok(())
}

async fn run_listener<F, Fut>(
    name: &'static str,
    addr: &str,
    tarpit: bool,
    handler: F,
) -> Result<(), Box<dyn Error>>
where
    F: Fn(TcpStream, SocketAddr, bool) -> Fut + Send + Sync + 'static,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    let listener = TcpListener::bind(addr).await?;
    println!("  [READY] {name:<6} honeypot dang lang nghe tai {addr}");
    loop {
        let (stream, peer) = listener.accept().await?;
        let fut = handler(stream, peer, tarpit);
        tokio::spawn(fut);
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("report") {
        cmd_report()?;
        return Ok(());
    }

    let tarpit = args.iter().any(|a| a == "--tarpit");
    println!(
        "[LOW-INTERACTION HONEYPOT v2] Khoi dong 3 dich vu bay | tarpit={tarpit} | log={LOG_FILE}"
    );
    println!("  Xem bao cao: cargo run -- report | Nhan Ctrl+C de dung.\n");

    let ssh_task = run_listener("SSH", "127.0.0.1:12222", tarpit, handle_ssh);
    let telnet_task = run_listener("TELNET", "127.0.0.1:12323", tarpit, handle_telnet);
    let http_task = run_listener("HTTP", "127.0.0.1:18081", tarpit, handle_http);

    tokio::try_join!(ssh_task, telnet_task, http_task)?;
    Ok(())
}

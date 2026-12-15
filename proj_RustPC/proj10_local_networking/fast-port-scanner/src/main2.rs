// Sang Bước 2 của fast-port-scanner: bổ sung Banner Grabbing — ngay khi bắt tay TCP thành công trên một cổng mở, chương trình tự động đọc chuỗi chào từ các dịch vụ chủ động gửi banner (SSH, FTP, SMTP...) hoặc gửi gói HEAD / HTTP/1.0 để trích xuất mã trạng thái và header Server: của máy chủ web.

use std::env;
use std::error::Error;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt}; // [M] Đọc/ghi dữ liệu bất đồng bộ trên TcpStream để lấy banner
use tokio::net::{lookup_host, TcpStream};
use tokio::sync::Semaphore;
use tokio::time::timeout;

// [M] Lưu thông tin 1 cổng đang mở kèm chuỗi banner nhận diện dịch vụ (nếu có)
struct OpenPort {
    port: u16,
    banner: Option<String>,
}

fn common_service_name(port: u16) -> &'static str {
    match port {
        21 => "FTP",
        22 => "SSH",
        23 => "Telnet",
        25 => "SMTP",
        53 => "DNS",
        80 => "HTTP",
        110 => "POP3",
        135 => "MSRPC",
        139 => "NetBIOS",
        143 => "IMAP",
        443 => "HTTPS",
        445 => "SMB",
        1433 => "MSSQL",
        3306 => "MySQL",
        3389 => "RDP",
        5432 => "PostgreSQL",
        5900 => "VNC",
        6379 => "Redis",
        8000 => "HTTP-Alt",
        8080 => "HTTP-Proxy",
        8443 => "HTTPS-Alt",
        9222 => "Chrome-CDP",
        27017 => "MongoDB",
        _ => "unknown",
    }
}

fn parse_port_range(spec: &str) -> Result<(u16, u16), Box<dyn Error>> {
    if let Some((start_str, end_str)) = spec.split_once('-') {
        let start: u16 = start_str.parse()?;
        let end: u16 = end_str.parse()?;
        if start == 0 || start > end {
            return Err(format!("Dai cong khong hop le: {spec} (phai tu 1..=65535 va start <= end)").into());
        }
        Ok((start, end))
    } else {
        let single: u16 = spec.parse()?;
        if single == 0 {
            return Err("Cong TCP phai lon hon 0".into());
        }
        Ok((single, single))
    }
}

async fn resolve_target(target: &str) -> Result<IpAddr, Box<dyn Error>> {
    if let Ok(ip) = target.parse::<IpAddr>() {
        return Ok(ip);
    }
    let mut addrs = lookup_host(format!("{target}:80")).await?;
    addrs
        .next()
        .map(|sa| sa.ip())
        .ok_or_else(|| format!("Khong phan giai duoc dia chi: {target}").into())
}

// [M] Làm sạch dữ liệu banner nhị phân/nhiều dòng thành 1 dòng ASCII gọn gàng để in bảng
fn sanitize_banner(raw: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(raw);
    let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty());
    let first = lines.next()?;

    // Nếu là phản hồi HTTP, ghép thêm header `Server:` nếu server có trả về
    let summary = if first.starts_with("HTTP/") {
        let server_hdr = lines
            .find(|l| l.len() > 7 && l[..7].eq_ignore_ascii_case("server:"))
            .map(|l| l[7..].trim());
        match server_hdr {
            Some(srv) => format!("{first} | Server: {srv}"),
            None => first.to_string(),
        }
    } else {
        first.to_string()
    };

    let clean: String = summary
        .chars()
        .filter(|c| c.is_ascii_graphic() || *c == ' ')
        .take(64)
        .collect();

    if clean.is_empty() {
        None
    } else {
        Some(clean)
    }
}

// [M] Thử lấy banner: đọc thụ động trước (SSH/FTP/SMTP), nếu im lặng thì gửi thăm dò HTTP HEAD
async fn grab_banner(mut stream: TcpStream, host: &str) -> Option<String> {
    let mut buf = [0_u8; 512];

    // 1. Đọc thụ động 250ms cho các dịch vụ tự gửi lời chào ngay khi kết nối
    if let Ok(Ok(n)) = timeout(Duration::from_millis(250), stream.read(&mut buf)).await {
        if n > 0 {
            return sanitize_banner(&buf[..n]);
        }
    }

    // 2. Gửi gói thăm dò HTTP HEAD nhẹ nếu server chờ client nói trước
    let probe = format!("HEAD / HTTP/1.0\r\nHost: {host}\r\nUser-Agent: fast-port-scanner\r\n\r\n");
    if timeout(Duration::from_millis(250), stream.write_all(probe.as_bytes()))
        .await
        .is_err()
    {
        return None;
    }

    if let Ok(Ok(n)) = timeout(Duration::from_millis(350), stream.read(&mut buf)).await {
        if n > 0 {
            return sanitize_banner(&buf[..n]);
        }
    }

    None
}

// [M] Mở rộng probe_port: khi kết nối thành công thì gọi luôn grab_banner trên chính TcpStream đó
async fn probe_port(ip: IpAddr, host: &str, port: u16, timeout_ms: u64) -> Option<OpenPort> {
    let addr = SocketAddr::new(ip, port);
    match timeout(Duration::from_millis(timeout_ms), TcpStream::connect(addr)).await {
        Ok(Ok(stream)) => {
            let banner = grab_banner(stream, host).await;
            Some(OpenPort { port, banner })
        }
        _ => None,
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let target_arg = env::args().nth(1).unwrap_or_else(|| "127.0.0.1".to_string());
    let range_arg = env::args().nth(2).unwrap_or_else(|| "1-1024".to_string());
    let timeout_ms: u64 = env::args()
        .nth(3)
        .map(|s| s.parse())
        .transpose()?
        .unwrap_or(300);
    let concurrency: usize = env::args()
        .nth(4)
        .map(|s| s.parse())
        .transpose()?
        .unwrap_or(500);

    let ip = resolve_target(&target_arg).await?;
    let (start_port, end_port) = parse_port_range(&range_arg)?;
    let total_ports = (end_port as usize) - (start_port as usize) + 1;

    println!("[PORT-SCANNER] Muc tieu   : {target_arg} ({ip})");
    println!("[PORT-SCANNER] Dai cong   : {start_port}..={end_port} ({total_ports} cong)");
    println!("[PORT-SCANNER] Cau hinh   : timeout = {timeout_ms} ms | concurrency = {concurrency}\n");

    let started = Instant::now();
    let semaphore = Arc::new(Semaphore::new(concurrency));
    let host_arc = Arc::new(target_arg.clone()); // [M] Chia sẻ tên host cho các task gửi HTTP Host header
    let mut handles = Vec::with_capacity(total_ports);

    for port in start_port..=end_port {
        let permit = Arc::clone(&semaphore).acquire_owned().await?;
        let host_clone = Arc::clone(&host_arc); // [M]
        let handle = tokio::spawn(async move {
            let _permit = permit;
            probe_port(ip, &host_clone, port, timeout_ms).await // [M]
        });
        handles.push(handle);
    }

    let mut open_ports = Vec::new();
    for handle in handles {
        if let Ok(Some(item)) = handle.await { // [M]
            open_ports.push(item);
        }
    }
    open_ports.sort_unstable_by_key(|p| p.port); // [M] Sắp xếp theo số cổng tăng dần

    let elapsed = started.elapsed().as_secs_f64();
    if open_ports.is_empty() {
        println!("Khong phat hien cong TCP nao dang mo trong dai {start_port}..={end_port}.");
    } else {
        println!("{:<10} {:<8} {:<12} {}", "PORT", "STATE", "SERVICE", "BANNER"); // [M] Thêm cột BANNER
        println!("{}", "-".repeat(72));
        for item in &open_ports {
            let banner_str = item.banner.as_deref().unwrap_or("-"); // [M]
            println!(
                "{:<10} {:<8} {:<12} {}",
                format!("{}/tcp", item.port),
                "OPEN",
                common_service_name(item.port),
                banner_str
            );
        }
    }

    println!(
        "\n[DONE] Da quet {} cong trong {:.2}s ({:.0} cong/giay) | Tim thay {} cong OPEN.",
        total_ports,
        elapsed,
        total_ports as f64 / elapsed.max(0.001),
        open_ports.len()
    );

    Ok(())
}

// 2. Chạy và kiểm tra
// # 1. Quét thử trên localhost (hoặc cổng web cục bộ đang chạy)
// cargo run -- 127.0.0.1 1-1024

// # 2. Quét thử một trang web công khai cổng 80 để thấy rõ Banner HTTP + Server header
// cargo run -- example.com 80 1000 10
// Với example.com cổng 80, cột BANNER sẽ hiển thị trực tiếp mã phản hồi HTTP/1.0 200 OK | Server: ....

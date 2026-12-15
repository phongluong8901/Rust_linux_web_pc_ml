use std::env; // Đọc địa chỉ IP, dải cổng, timeout và mức độ song song từ dòng lệnh
use std::error::Error; // Kiểu lỗi tổng quát cho hàm main
use std::net::{IpAddr, SocketAddr}; // Biểu diễn địa chỉ IP và cặp IP:Port
use std::sync::Arc; // Chia sẻ Semaphore giữa hàng nghìn task Tokio chạy đồng thời
use std::time::{Duration, Instant}; // Đo tổng thời gian quét và đặt giới hạn chờ mỗi cổng
use tokio::net::{lookup_host, TcpStream}; // Phân giải tên miền và mở kết nối TCP bất đồng bộ
use tokio::sync::Semaphore; // Giới hạn số kết nối TCP mở cùng lúc (tránh cạn socket trên Windows)
use tokio::time::timeout; // Ngắt kết nối nếu cổng không phản hồi (filtered / dropped)

// Ánh xạ số cổng TCP quen thuộc sang tên dịch vụ tương ứng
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

// Phân tích chuỗi dải cổng dạng "1-1024" hoặc một cổng đơn "80" thành (start, end)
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

// Phân giải tham số mục tiêu (IPv4 trực tiếp hoặc hostname như "localhost") thành IpAddr
async fn resolve_target(target: &str) -> Result<IpAddr, Box<dyn Error>> {
    if let Ok(ip) = target.parse::<IpAddr>() {
        return Ok(ip); // Nếu người dùng nhập thẳng IP (vd: 127.0.0.1) thì dùng luôn
    }
    let mut addrs = lookup_host(format!("{target}:80")).await?; // Phân giải DNS bất đồng bộ
    addrs
        .next()
        .map(|sa| sa.ip())
        .ok_or_else(|| format!("Khong phan giai duoc dia chi: {target}").into())
}

// Thử bắt tay TCP 3 bước (SYN -> SYN/ACK) tới 1 cổng duy nhất trong giới hạn timeout
async fn probe_port(ip: IpAddr, port: u16, timeout_ms: u64) -> Option<u16> {
    let addr = SocketAddr::new(ip, port);
    match timeout(Duration::from_millis(timeout_ms), TcpStream::connect(addr)).await {
        Ok(Ok(_stream)) => Some(port), // Kết nối thành công -> cổng đang OPEN
        _ => None,                     // Bị từ chối (RST) hoặc hết giờ (timeout) -> bỏ qua
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    // Cú pháp: cargo run -- [target_ip] [start-end] [timeout_ms] [concurrency]
    let target_arg = env::args().nth(1).unwrap_or_else(|| "127.0.0.1".to_string());
    let range_arg = env::args().nth(2).unwrap_or_else(|| "1-1024".to_string());
    let timeout_ms: u64 = env::args()
        .nth(3)
        .map(|s| s.parse())
        .transpose()?
        .unwrap_or(300); // Mặc định chờ tối đa 300ms cho mỗi cổng trên mạng LAN/Localhost
    let concurrency: usize = env::args()
        .nth(4)
        .map(|s| s.parse())
        .transpose()?
        .unwrap_or(500); // Mặc định mở tối đa 500 kết nối song song cùng lúc

    let ip = resolve_target(&target_arg).await?;
    let (start_port, end_port) = parse_port_range(&range_arg)?;
    let total_ports = (end_port as usize) - (start_port as usize) + 1;

    println!("[PORT-SCANNER] Muc tieu   : {target_arg} ({ip})");
    println!("[PORT-SCANNER] Dai cong   : {start_port}..={end_port} ({total_ports} cong)");
    println!("[PORT-SCANNER] Cau hinh   : timeout = {timeout_ms} ms | concurrency = {concurrency}\n");

    let started = Instant::now(); // Bấm giờ đo tốc độ quét
    let semaphore = Arc::new(Semaphore::new(concurrency)); // Tạo bộ đếm giấy phép giới hạn luồng đồng thời
    let mut handles = Vec::with_capacity(total_ports); // Lưu JoinHandle của toàn bộ task quét

    for port in start_port..=end_port {
        let permit = Arc::clone(&semaphore).acquire_owned().await?; // Chờ đến khi có 1 slot trống
        let handle = tokio::spawn(async move {
            let _permit = permit; // Giữ giấy phép suốt vòng đời task, tự trả lại khi task xong
            probe_port(ip, port, timeout_ms).await
        });
        handles.push(handle);
    }

    let mut open_ports = Vec::new();
    for handle in handles {
        if let Ok(Some(port)) = handle.await {
            open_ports.push(port); // Thu thập các cổng đang mở
        }
    }
    open_ports.sort_unstable(); // Sắp xếp tăng dần theo số cổng cho dễ đọc

    let elapsed = started.elapsed().as_secs_f64();
    if open_ports.is_empty() {
        println!("Khong phat hien cong TCP nao dang mo trong dai {start_port}..={end_port}.");
    } else {
        println!("{:<10} {:<10} {}", "PORT", "STATE", "SERVICE");
        println!("{}", "-".repeat(36));
        for port in &open_ports {
            println!("{:<10} {:<10} {}", format!("{port}/tcp"), "OPEN", common_service_name(*port));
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

// 4. Chạy và kiểm tra
// # 1. Quét nhanh 1024 cổng đầu tiên trên chính máy tính của bạn (localhost)
// cargo run -- 127.0.0.1 1-1024

// # 2. Thử quét dải rộng hơn (1 đến 10000) với timeout 200ms và 1000 kết nối song song
// cargo run -- 127.0.0.1 1-10000 200 1000
// Kết quả sẽ liệt kê ngay các cổng đang mở trên Windows (ví dụ 135/tcp MSRPC, 445/tcp SMB, 3389/tcp RDP, hoặc các cổng dev cục bộ) kèm tốc độ quét hàng nghìn cổng/giây.

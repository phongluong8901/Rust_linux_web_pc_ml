// Sang Bước 3 (bước cuối của fast-port-scanner & Nhóm 10): mở rộng sang quét toàn bộ mạng LAN theo dải /24 (ví dụ 192.168.1.0/24), hỗ trợ danh sách cổng linh hoạt (1-1024, 22,80,443,445,8080 hoặc từ khóa common) và xuất báo cáo thiết bị đang hoạt động ra file JSON (--out lan_scan.json).

use std::collections::BTreeMap; // [M] Gom nhóm kết quả cổng mở theo từng IP đã sắp xếp sẵn
use std::env;
use std::error::Error;
use std::fs; // [M] Ghi báo cáo quét mạng ra file JSON
use std::net::{IpAddr, Ipv4Addr, SocketAddr}; // [M] Thêm Ipv4Addr để sinh 254 IP của dải mạng /24
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{lookup_host, TcpStream};
use tokio::sync::Semaphore;
use tokio::time::timeout;

// [M] Danh sách các cổng dịch vụ phổ biến dùng khi quét nhanh toàn bộ mạng LAN /24
const COMMON_LAN_PORTS: &[u16] = &[
    21, 22, 23, 53, 80, 135, 139, 443, 445, 1433, 3306, 3389, 5432, 5900, 6379, 8000, 8080, 8443,
    9222,
];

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

// [M] Hỗ trợ nhiều định dạng cổng: "common", dải "1-1024", hoặc danh sách "22,80,443,8080"
fn parse_ports(spec: &str) -> Result<Vec<u16>, Box<dyn Error>> {
    if spec.eq_ignore_ascii_case("common") {
        return Ok(COMMON_LAN_PORTS.to_vec());
    }

    let mut ports = Vec::new();
    for part in spec.split(',') {
        let token = part.trim();
        if token.is_empty() {
            continue;
        }
        if let Some((start_str, end_str)) = token.split_once('-') {
            let start: u16 = start_str.parse()?;
            let end: u16 = end_str.parse()?;
            if start == 0 || start > end {
                return Err(format!("Dai cong khong hop le: {token}").into());
            }
            ports.extend(start..=end);
        } else {
            let single: u16 = token.parse()?;
            if single == 0 {
                return Err("Cong TCP phai lon hon 0".into());
            }
            ports.push(single);
        }
    }

    ports.sort_unstable();
    ports.dedup();
    if ports.is_empty() {
        return Err("Danh sach cong rong".into());
    }
    Ok(ports)
}

// [M] Phân giải mục tiêu: hỗ trợ cả 1 IP/hostname đơn lẫn dải mạng LAN CIDR /24 (vd: 192.168.1.0/24)
async fn resolve_targets(target: &str) -> Result<Vec<IpAddr>, Box<dyn Error>> {
    if let Some(base_str) = target.strip_suffix("/24") {
        let base_ip: Ipv4Addr = base_str.parse()?;
        let [a, b, c, _] = base_ip.octets();
        let ips = (1_u8..=254)
            .map(|host| IpAddr::V4(Ipv4Addr::new(a, b, c, host)))
            .collect();
        return Ok(ips);
    }

    if let Ok(ip) = target.parse::<IpAddr>() {
        return Ok(vec![ip]);
    }

    let mut addrs = lookup_host(format!("{target}:80")).await?;
    let ip = addrs
        .next()
        .map(|sa| sa.ip())
        .ok_or_else(|| format!("Khong phan giai duoc dia chi: {target}"))?;
    Ok(vec![ip])
}

fn sanitize_banner(raw: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(raw);
    let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty());
    let first = lines.next()?;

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

async fn grab_banner(mut stream: TcpStream, host: &str) -> Option<String> {
    let mut buf = [0_u8; 512];

    if let Ok(Ok(n)) = timeout(Duration::from_millis(250), stream.read(&mut buf)).await {
        if n > 0 {
            return sanitize_banner(&buf[..n]);
        }
    }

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

async fn probe_port(ip: IpAddr, host: &str, port: u16, timeout_ms: u64) -> Option<(IpAddr, OpenPort)> { // [M] Trả về kèm IpAddr
    let addr = SocketAddr::new(ip, port);
    match timeout(Duration::from_millis(timeout_ms), TcpStream::connect(addr)).await {
        Ok(Ok(stream)) => {
            let banner = grab_banner(stream, host).await;
            Some((ip, OpenPort { port, banner }))
        }
        _ => None,
    }
}

// [M] Escape chuỗi an toàn khi xuất JSON không cần thêm crate serde
fn escape_json(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

// [M] Xuất toàn bộ thiết bị và cổng mở tìm thấy ra file JSON có cấu trúc
fn write_json_report(
    path: &str,
    target: &str,
    elapsed_secs: f64,
    results: &BTreeMap<IpAddr, Vec<OpenPort>>,
) -> Result<(), Box<dyn Error>> {
    let mut json = String::new();
    json.push_str("{\n");
    json.push_str(&format!("  \"target\": \"{}\",\n", escape_json(target)));
    json.push_str(&format!("  \"elapsed_secs\": {:.2},\n", elapsed_secs));
    json.push_str(&format!("  \"active_hosts\": {},\n", results.len()));
    json.push_str("  \"hosts\": [\n");

    let host_count = results.len();
    for (h_idx, (ip, ports)) in results.iter().enumerate() {
        json.push_str("    {\n");
        json.push_str(&format!("      \"ip\": \"{ip}\",\n"));
        json.push_str("      \"open_ports\": [\n");
        for (p_idx, p) in ports.iter().enumerate() {
            let banner_json = match &p.banner {
                Some(b) => format!("\"{}\"", escape_json(b)),
                None => "null".to_string(),
            };
            let comma = if p_idx + 1 < ports.len() { "," } else { "" };
            json.push_str(&format!(
                "        {{ \"port\": {}, \"service\": \"{}\", \"banner\": {} }}{comma}\n",
                p.port,
                common_service_name(p.port),
                banner_json
            ));
        }
        json.push_str("      ]\n");
        let host_comma = if h_idx + 1 < host_count { "," } else { "" };
        json.push_str(&format!("    }}{host_comma}\n"));
    }

    json.push_str("  ]\n}\n");
    fs::write(path, json)?;
    Ok(())
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    // [M] Tách cờ `--out <file.json>` khỏi các tham số vị trí (target, ports, timeout_ms, concurrency)
    let raw_args: Vec<String> = env::args().skip(1).collect();
    let mut positional: Vec<String> = Vec::new();
    let mut out_file: Option<String> = None;

    let mut i = 0;
    while i < raw_args.len() {
        if raw_args[i] == "--out" || raw_args[i] == "-o" {
            let val = raw_args.get(i + 1).ok_or("Thieu ten file cho --out")?;
            out_file = Some(val.clone());
            i += 2;
        } else {
            positional.push(raw_args[i].clone());
            i += 1;
        }
    }

    let target_arg = positional
        .first()
        .cloned()
        .unwrap_or_else(|| "127.0.0.1".to_string());
    let default_ports = if target_arg.ends_with("/24") {
        "common"
    } else {
        "1-1024"
    }; // [M] Mặc định quét 19 cổng phổ biến nếu quét cả dải LAN /24
    let range_arg = positional
        .get(1)
        .cloned()
        .unwrap_or_else(|| default_ports.to_string());
    let timeout_ms: u64 = positional
        .get(2)
        .map(|s| s.parse())
        .transpose()?
        .unwrap_or(250);
    let concurrency: usize = positional
        .get(3)
        .map(|s| s.parse())
        .transpose()?
        .unwrap_or(800);

    let targets = resolve_targets(&target_arg).await?; // [M]
    let ports = parse_ports(&range_arg)?; // [M]
    let total_probes = targets.len() * ports.len();

    println!(
        "[PORT-SCANNER] Muc tieu   : {target_arg} ({} host)", // [M]
        targets.len()
    );
    println!(
        "[PORT-SCANNER] So cong    : {} cong/host | Tong luot tham do: {}", // [M]
        ports.len(),
        total_probes
    );
    println!("[PORT-SCANNER] Cau hinh   : timeout = {timeout_ms} ms | concurrency = {concurrency}\n");

    let started = Instant::now();
    let semaphore = Arc::new(Semaphore::new(concurrency));
    let mut handles = Vec::with_capacity(total_probes);

    // [M] Quét đồng thời tổ hợp (IP x Port) trên toàn bộ danh sách host
    for ip in targets {
        let host_label = Arc::new(ip.to_string());
        for &port in &ports {
            let permit = Arc::clone(&semaphore).acquire_owned().await?;
            let host_clone = Arc::clone(&host_label);
            let handle = tokio::spawn(async move {
                let _permit = permit;
                probe_port(ip, &host_clone, port, timeout_ms).await
            });
            handles.push(handle);
        }
    }

    let mut results: BTreeMap<IpAddr, Vec<OpenPort>> = BTreeMap::new(); // [M] Gom cổng mở theo từng IP
    let mut total_open = 0_usize;
    for handle in handles {
        if let Ok(Some((ip, item))) = handle.await {
            results.entry(ip).or_default().push(item);
            total_open += 1;
        }
    }
    for open_list in results.values_mut() {
        open_list.sort_unstable_by_key(|p| p.port);
    }

    let elapsed = started.elapsed().as_secs_f64();
    if results.is_empty() {
        println!("Khong phat hien thiet bi/cong TCP nao dang mo.");
    } else {
        for (ip, open_list) in &results { // [M] In bảng kết quả theo từng thiết bị tìm thấy
            println!("=== Host: {ip} ({} cong OPEN) ===", open_list.len());
            println!("{:<10} {:<8} {:<12} {}", "PORT", "STATE", "SERVICE", "BANNER");
            println!("{}", "-".repeat(72));
            for item in open_list {
                let banner_str = item.banner.as_deref().unwrap_or("-");
                println!(
                    "{:<10} {:<8} {:<12} {}",
                    format!("{}/tcp", item.port),
                    "OPEN",
                    common_service_name(item.port),
                    banner_str
                );
            }
            println!();
        }
    }

    println!(
        "[DONE] Da tham do {} luot trong {:.2}s ({:.0} luot/giay) | {} host hoat dong | {} cong OPEN.",
        total_probes,
        elapsed,
        total_probes as f64 / elapsed.max(0.001),
        results.len(),
        total_open
    );

    if let Some(path) = out_file { // [M] Xuất file báo cáo JSON nếu người dùng truyền --out
        write_json_report(&path, &target_arg, elapsed, &results)?;
        println!("[EXPORT] Da luu bao cao JSON -> {path}");
    }

    Ok(())
}

// 2. Chạy và kiểm tra
// # 1. Quét toàn bộ mạng LAN /24 (thay 192.168.1.0/24 bằng lớp mạng Wi-Fi của bạn) và xuất báo cáo JSON
// cargo run -- 192.168.1.0/24 common 200 1000 --out lan_scan.json

// # 2. Xem báo cáo JSON vừa tạo
// Get-Content lan_scan.json
// Trong vài giây, chương trình sẽ liệt kê toàn bộ thiết bị đang bật trong mạng LAN (router, PC, Orange Pi, ESP32/NAS...) cùng cổng mở và banner, đồng thời lưu vào lan_scan.json.

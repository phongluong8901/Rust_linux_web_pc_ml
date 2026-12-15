// Sang Bước 2 của mini-pihole: nạp danh sách tên miền quảng cáo/tracking từ file blocklist.txt (hỗ trợ cả định dạng tên miền thuần lẫn định dạng file hosts, tự động chặn toàn bộ subdomain con) và tự đóng gói gói tin DNS nhị phân trả về IP rỗng 0.0.0.0 (A) hoặc :: (AAAA) ngay tại máy.

use std::collections::HashSet; // [M] Lưu tập tên miền bị chặn để tra cứu tốc độ O(1)
use std::env;
use std::error::Error;
use std::fs; // [M] Đọc hoặc tự khởi tạo file blocklist.txt mẫu
use std::net::SocketAddr;
use std::path::Path; // [M] Kiểm tra file blocklist.txt đã tồn tại hay chưa
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::net::UdpSocket;
use tokio::time::timeout;

const UPSTREAMS: [&str; 2] = ["1.1.1.1:53", "8.8.8.8:53"];
const BLOCKLIST_FILE: &str = "blocklist.txt"; // [M] File chứa danh sách tên miền quảng cáo/tracking

// [M] Tạo file blocklist.txt mẫu nếu chưa có để kiểm tra chặn quảng cáo ngay lập tức
fn ensure_default_blocklist(path: &str) {
    if Path::new(path).exists() {
        return;
    }
    let sample = "\
# Danh sach ten mien quang cao / tracking (moi dong 1 ten mien, tu dong chan ca subdomain)
doubleclick.net
googleadservices.com
googlesyndication.com
analytics.google.com
ads.tiktok.com
tracking.example.com
";
    let _ = fs::write(path, sample);
}

// [M] Đọc blocklist.txt thành HashSet (hỗ trợ cả dòng 'domain.com' lẫn '0.0.0.0 domain.com')
fn load_blocklist(path: &str) -> HashSet<String> {
    ensure_default_blocklist(path);
    let mut set = HashSet::new();
    let Ok(content) = fs::read_to_string(path) else {
        return set;
    };

    for raw_line in content.lines() {
        // Cắt bỏ phần ghi chú sau dấu '#'
        let line = raw_line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        // Nếu dòng có dạng file hosts ("0.0.0.0 ads.com"), lấy phần tử cuối cùng làm tên miền
        let domain = line.split_whitespace().last().unwrap_or("");
        let clean = domain.trim_end_matches('.').to_ascii_lowercase();
        if !clean.is_empty() && clean != "localhost" {
            set.insert(clean);
        }
    }
    set
}

// [M] Kiểm tra tên miền có nằm trong blocklist hoặc là subdomain của một tên miền bị chặn không
fn is_blocked(domain: &str, blocklist: &HashSet<String>) -> bool {
    let mut current = domain.trim_end_matches('.');
    loop {
        if blocklist.contains(current) {
            return true;
        }
        // Cắt dần nhãn ngoài cùng bên trái: "ad.doubleclick.net" -> "doubleclick.net"
        match current.split_once('.') {
            Some((_, parent)) => current = parent,
            None => return false,
        }
    }
}

// Giải mã Header + Question của gói tin DNS; trả thêm `question_end` (vị trí kết thúc phần Question)
fn parse_dns_question(packet: &[u8]) -> Option<(u16, String, u16, usize)> { // [M] Thêm usize trả về offset cuối Question
    if packet.len() < 12 {
        return None;
    }

    let tx_id = u16::from_be_bytes([packet[0], packet[1]]);
    let mut idx = 12;
    let mut labels: Vec<String> = Vec::new();

    loop {
        if idx >= packet.len() {
            return None;
        }
        let len = packet[idx] as usize;
        if len == 0 {
            idx += 1;
            break;
        }
        if (len & 0xC0) != 0 {
            return None;
        }
        idx += 1;
        if idx + len > packet.len() {
            return None;
        }
        let label = String::from_utf8_lossy(&packet[idx..idx + len]).to_ascii_lowercase();
        labels.push(label);
        idx += len;
    }

    if idx + 4 > packet.len() {
        return None;
    }
    let qtype = u16::from_be_bytes([packet[idx], packet[idx + 1]]);
    let question_end = idx + 4; // [M] 2 byte QTYPE + 2 byte QCLASS
    Some((tx_id, labels.join("."), qtype, question_end)) // [M]
}

fn qtype_name(qtype: u16) -> &'static str {
    match qtype {
        1 => "A",
        28 => "AAAA",
        5 => "CNAME",
        12 => "PTR",
        15 => "MX",
        16 => "TXT",
        65 => "HTTPS",
        _ => "OTHER",
    }
}

// [M] Tự đóng gói gói tin phản hồi DNS nhị phân trả về 0.0.0.0 (A) hoặc :: (AAAA) khi chặn quảng cáo
fn build_sinkhole_response(query: &[u8], qtype: u16, question_end: usize) -> Vec<u8> {
    let has_answer = qtype == 1 || qtype == 28; // Chỉ gắn bản ghi Answer cho IPv4 (A) và IPv6 (AAAA)
    let mut resp = Vec::with_capacity(question_end + 32);

    // 1. Header DNS 12 byte
    resp.extend_from_slice(&query[0..2]);              // Giữ nguyên Transaction ID của client
    resp.push(0x80 | (query[2] & 0x01));               // QR = 1 (Response), giữ nguyên bit RD
    resp.push(0x80);                                   // RA = 1 (Recursion Available), RCODE = 0 (NoError)
    resp.extend_from_slice(&1_u16.to_be_bytes());      // QDCOUNT = 1 câu hỏi
    let ancount: u16 = if has_answer { 1 } else { 0 }; // ANCOUNT = 1 câu trả lời (hoặc 0 nếu là HTTPS/CNAME)
    resp.extend_from_slice(&ancount.to_be_bytes());
    resp.extend_from_slice(&0_u16.to_be_bytes());      // NSCOUNT = 0
    resp.extend_from_slice(&0_u16.to_be_bytes());      // ARCOUNT = 0

    // 2. Sao chép nguyên vẹn phần Question (QNAME + QTYPE + QCLASS)
    resp.extend_from_slice(&query[12..question_end]);

    // 3. Gắn phần Answer trỏ về IP rỗng (Sinkhole)
    if qtype == 1 {
        resp.extend_from_slice(&[0xC0, 0x0C]);         // Con trỏ nén DNS trỏ về offset 12 (tên miền ở Question)
        resp.extend_from_slice(&1_u16.to_be_bytes());  // TYPE = A (1)
        resp.extend_from_slice(&1_u16.to_be_bytes());  // CLASS = IN (1)
        resp.extend_from_slice(&300_u32.to_be_bytes());// TTL = 300 giây
        resp.extend_from_slice(&4_u16.to_be_bytes());  // RDLENGTH = 4 byte IPv4
        resp.extend_from_slice(&[0, 0, 0, 0]);         // RDATA = 0.0.0.0
    } else if qtype == 28 {
        resp.extend_from_slice(&[0xC0, 0x0C]);         // Con trỏ nén DNS trỏ về offset 12
        resp.extend_from_slice(&28_u16.to_be_bytes()); // TYPE = AAAA (28)
        resp.extend_from_slice(&1_u16.to_be_bytes());  // CLASS = IN (1)
        resp.extend_from_slice(&300_u32.to_be_bytes());// TTL = 300 giây
        resp.extend_from_slice(&16_u16.to_be_bytes()); // RDLENGTH = 16 byte IPv6
        resp.extend_from_slice(&[0_u8; 16]);           // RDATA = ::
    }

    resp
}

fn build_servfail_response(query: &[u8]) -> Option<Vec<u8>> {
    if query.len() < 12 {
        return None;
    }
    let mut resp = query.to_vec();
    resp[2] = 0x80 | (query[2] & 0x01);
    resp[3] = 0x82;
    resp[6..12].fill(0);
    Some(resp)
}

async fn forward_to_upstream(
    query: &[u8],
    upstream: &str,
) -> Result<Vec<u8>, Box<dyn Error + Send + Sync>> {
    let sock = UdpSocket::bind("0.0.0.0:0").await?;
    sock.send_to(query, upstream).await?;

    let mut resp_buf = [0_u8; 4096];
    let (len, _) = timeout(Duration::from_millis(1200), sock.recv_from(&mut resp_buf)).await??;
    Ok(resp_buf[..len].to_vec())
}

async fn handle_dns_request(
    server_sock: Arc<UdpSocket>,
    blocklist: Arc<HashSet<String>>, // [M] Danh sách tên miền chặn dùng chung cho mọi task
    client_addr: SocketAddr,
    query: Vec<u8>,
) {
    let started = Instant::now();

    let Some((tx_id, domain, qtype, question_end)) = parse_dns_question(&query) else { // [M]
        return;
    };

    // [M] Kiểm tra blocklist trước khi gọi mạng ra ngoài: nếu khớp -> chặn ngay lập tức trong < 0.1ms
    if is_blocked(&domain, &blocklist) {
        let sinkhole_pkt = build_sinkhole_response(&query, qtype, question_end);
        let _ = server_sock.send_to(&sinkhole_pkt, client_addr).await;
        let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
        let sink_ip = if qtype == 28 { "::" } else { "0.0.0.0" };
        println!(
            "[BLOCKED] {:<6} | {:<34} | ID: 0x{:04x} | -> {} ({:.2} ms)",
            qtype_name(qtype),
            domain,
            tx_id,
            sink_ip,
            elapsed_ms
        );
        return;
    }

    for upstream in UPSTREAMS {
        if let Ok(response) = forward_to_upstream(&query, upstream).await {
            let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
            println!(
                "[FORWARD] {:<6} | {:<34} | ID: 0x{:04x} | -> {} ({:.1} ms)",
                qtype_name(qtype),
                domain,
                tx_id,
                upstream,
                elapsed_ms
            );
            let _ = server_sock.send_to(&response, client_addr).await;
            return;
        }
    }

    eprintln!("[ERROR]   Khong phan giai duoc '{domain}' qua tat ca upstream DNS");
    if let Some(fail_pkt) = build_servfail_response(&query) {
        let _ = server_sock.send_to(&fail_pkt, client_addr).await;
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let bind_addr = env::args()
        .nth(1)
        .unwrap_or_else(|| "127.0.0.1:10553".to_string());

    let blocklist = Arc::new(load_blocklist(BLOCKLIST_FILE)); // [M] Nạp danh sách tên miền chặn vào Arc<HashSet>
    let socket = Arc::new(UdpSocket::bind(&bind_addr).await?);

    println!("[MINI-PIHOLE] DNS Server dang chay tai udp://{bind_addr}");
    println!(
        "[MINI-PIHOLE] Da nap {} ten mien chan tu '{BLOCKLIST_FILE}'", // [M]
        blocklist.len()
    );
    println!("[MINI-PIHOLE] Upstream DNS: {:?}\n", UPSTREAMS);

    let mut buf = [0_u8; 4096];

    loop {
        let (len, client_addr) = socket.recv_from(&mut buf).await?;
        let packet = buf[..len].to_vec();
        let sock_clone = Arc::clone(&socket);
        let list_clone = Arc::clone(&blocklist); // [M] Nhân bản con trỏ Arc sang task xử lý gói tin

        tokio::spawn(async move {
            handle_dns_request(sock_clone, list_clone, client_addr, packet).await; // [M]
        });
    }
}

// 2. Chạy và kiểm tra
// Khởi chạy mini-pihole ở Terminal 1:
// cargo run
// Mở Terminal 2 và chạy hàm kiểm tra truy vấn DNS cho cả tên miền sạch lẫn subdomain quảng cáo:
// function Test-MiniPihole($domain) {
//     $udp = New-Object System.Net.Sockets.UdpClient
//     $udp.Client.ReceiveTimeout = 3000
//     $bytes = New-Object System.Collections.Generic.List[byte]
//     $bytes.AddRange([byte[]]@(0xAB,0xCD, 0x01,0x00, 0x00,0x01, 0x00,0x00, 0x00,0x00, 0x00,0x00))
//     foreach ($label in $domain.Split('.')) {
//         $bytes.Add([byte]$label.Length)
//         $bytes.AddRange([System.Text.Encoding]::ASCII.GetBytes($label))
//     }
//     $bytes.AddRange([byte[]]@(0x00, 0x00,0x01, 0x00,0x01))
//     $pkt = $bytes.ToArray()
//     [void]$udp.Send($pkt, $pkt.Length, "127.0.0.1", 10553)
//     $ep = New-Object System.Net.IPEndPoint([System.Net.IPAddress]::Any, 0)
//     $resp = $udp.Receive([ref]$ep)
//     $udp.Close()
//     "$domain -> IPv4: $($resp[-4..-1] -join '.')"
// }

// Test-MiniPihole "rust-lang.org"
// Test-MiniPihole "ad.doubleclick.net"
// Test-MiniPihole "tracking.example.com"
// Terminal 2 sẽ trả về IP thực cho rust-lang.org và 0.0.0.0 cho ad.doubleclick.net lẫn tracking.example.com; Terminal 1 hiện rõ [FORWARD] và [BLOCKED].

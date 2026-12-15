// Sang Bước 3 (bước cuối của mini-pihole): tích hợp bộ nhớ đệm DNS Cache kèm thời gian sống (TTL) trong RAM để phản hồi các truy vấn lặp lại dưới 1ms, đồng thời bổ sung bộ đếm thống kê tỷ lệ chặn quảng cáo theo thời gian thực (AtomicU64).

use std::collections::{HashMap, HashSet}; // [M] Thêm HashMap lưu bộ nhớ đệm DNS Cache trong RAM
use std::env;
use std::error::Error;
use std::fs;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering}; // [M] Bộ đếm thống kê an toàn đa luồng không cần khóa Mutex
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::net::UdpSocket;
use tokio::sync::RwLock; // [M] Khóa đọc/ghi bất đồng bộ cho bảng DNS Cache (nhiều luồng đọc song song)
use tokio::time::timeout;

const UPSTREAMS: [&str; 2] = ["1.1.1.1:53", "8.8.8.8:53"];
const BLOCKLIST_FILE: &str = "blocklist.txt";
const MAX_CACHE_ENTRIES: usize = 5000; // [M] Giới hạn số bản ghi tối đa trong RAM để tránh phình bộ nhớ

// [M] Một mục lưu trữ trong DNS Cache kèm thời điểm hết hạn (TTL)
struct CacheEntry {
    response: Vec<u8>,   // Gói tin DNS phản hồi nguyên bản từ upstream
    expires_at: Instant, // Mốc thời gian bản ghi hết hiệu lực
}

// [M] Thống kê hoạt động thời gian thực của DNS Server
struct DnsStats {
    total: AtomicU64,     // Tổng số truy vấn DNS đã tiếp nhận
    blocked: AtomicU64,   // Số truy vấn quảng cáo/tracking đã chặn
    cached: AtomicU64,    // Số truy vấn trả lời trực tiếp từ RAM Cache
    forwarded: AtomicU64, // Số truy vấn phải chuyển tiếp ra 1.1.1.1 / 8.8.8.8
}

impl DnsStats {
    fn new() -> Self {
        Self {
            total: AtomicU64::new(0),
            blocked: AtomicU64::new(0),
            cached: AtomicU64::new(0),
            forwarded: AtomicU64::new(0),
        }
    }

    // [M] Định dạng chuỗi tóm tắt số liệu và tỷ lệ phần trăm chặn quảng cáo
    fn summary(&self) -> String {
        let total = self.total.load(Ordering::Relaxed);
        let blocked = self.blocked.load(Ordering::Relaxed);
        let cached = self.cached.load(Ordering::Relaxed);
        let forwarded = self.forwarded.load(Ordering::Relaxed);
        let block_pct = if total > 0 {
            (blocked as f64 / total as f64) * 100.0
        } else {
            0.0
        };
        format!(
            "Total: {total} | Blocked: {blocked} ({block_pct:.1}%) | Cache: {cached} | Fwd: {forwarded}"
        )
    }
}

// [M] Trạng thái dùng chung chia sẻ cho toàn bộ task xử lý gói tin UDP
struct ProxyState {
    blocklist: HashSet<String>,
    cache: RwLock<HashMap<(String, u16), CacheEntry>>,
    stats: DnsStats,
}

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

fn load_blocklist(path: &str) -> HashSet<String> {
    ensure_default_blocklist(path);
    let mut set = HashSet::new();
    let Ok(content) = fs::read_to_string(path) else {
        return set;
    };

    for raw_line in content.lines() {
        let line = raw_line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let domain = line.split_whitespace().last().unwrap_or("");
        let clean = domain.trim_end_matches('.').to_ascii_lowercase();
        if !clean.is_empty() && clean != "localhost" {
            set.insert(clean);
        }
    }
    set
}

fn is_blocked(domain: &str, blocklist: &HashSet<String>) -> bool {
    let mut current = domain.trim_end_matches('.');
    loop {
        if blocklist.contains(current) {
            return true;
        }
        match current.split_once('.') {
            Some((_, parent)) => current = parent,
            None => return false,
        }
    }
}

fn parse_dns_question(packet: &[u8]) -> Option<(u16, String, u16, usize)> {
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
    let question_end = idx + 4;
    Some((tx_id, labels.join("."), qtype, question_end))
}

// [M] Nhảy qua trường NAME trong bản ghi Answer (hỗ trợ cả con trỏ nén 0xC0xx lẫn nhãn thường)
fn skip_dns_name(packet: &[u8], mut offset: usize) -> Option<usize> {
    loop {
        let &len = packet.get(offset)?;
        if len == 0 {
            return Some(offset + 1);
        }
        if (len & 0xC0) == 0xC0 {
            if offset + 2 > packet.len() {
                return None;
            }
            return Some(offset + 2);
        }
        offset += 1 + (len as usize);
    }
}

// [M] Trích xuất giá trị TTL (giây) nhỏ nhất từ các bản ghi Answer trong gói phản hồi DNS
fn extract_min_ttl(packet: &[u8], question_end: usize) -> Option<u32> {
    if packet.len() < 12 || packet.len() < question_end {
        return None;
    }
    let ancount = u16::from_be_bytes([packet[6], packet[7]]);
    if ancount == 0 {
        return None;
    }

    let mut pos = question_end;
    let mut min_ttl: Option<u32> = None;

    for _ in 0..ancount {
        pos = skip_dns_name(packet, pos)?;
        if pos + 10 > packet.len() {
            return None;
        }
        let ttl = u32::from_be_bytes([
            packet[pos + 4],
            packet[pos + 5],
            packet[pos + 6],
            packet[pos + 7],
        ]);
        let rdlength = u16::from_be_bytes([packet[pos + 8], packet[pos + 9]]) as usize;
        pos += 10 + rdlength;
        if pos > packet.len() {
            return None;
        }
        min_ttl = Some(min_ttl.map_or(ttl, |cur| cur.min(ttl)));
    }

    min_ttl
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

fn build_sinkhole_response(query: &[u8], qtype: u16, question_end: usize) -> Vec<u8> {
    let has_answer = qtype == 1 || qtype == 28;
    let mut resp = Vec::with_capacity(question_end + 32);

    resp.extend_from_slice(&query[0..2]);
    resp.push(0x80 | (query[2] & 0x01));
    resp.push(0x80);
    resp.extend_from_slice(&1_u16.to_be_bytes());
    let ancount: u16 = if has_answer { 1 } else { 0 };
    resp.extend_from_slice(&ancount.to_be_bytes());
    resp.extend_from_slice(&0_u16.to_be_bytes());
    resp.extend_from_slice(&0_u16.to_be_bytes());

    resp.extend_from_slice(&query[12..question_end]);

    if qtype == 1 {
        resp.extend_from_slice(&[0xC0, 0x0C]);
        resp.extend_from_slice(&1_u16.to_be_bytes());
        resp.extend_from_slice(&1_u16.to_be_bytes());
        resp.extend_from_slice(&300_u32.to_be_bytes());
        resp.extend_from_slice(&4_u16.to_be_bytes());
        resp.extend_from_slice(&[0, 0, 0, 0]);
    } else if qtype == 28 {
        resp.extend_from_slice(&[0xC0, 0x0C]);
        resp.extend_from_slice(&28_u16.to_be_bytes());
        resp.extend_from_slice(&1_u16.to_be_bytes());
        resp.extend_from_slice(&300_u32.to_be_bytes());
        resp.extend_from_slice(&16_u16.to_be_bytes());
        resp.extend_from_slice(&[0_u8; 16]);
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
    state: Arc<ProxyState>, // [M] Nhận trạng thái gộp (blocklist + cache + stats)
    client_addr: SocketAddr,
    query: Vec<u8>,
) {
    let started = Instant::now();

    let Some((tx_id, domain, qtype, question_end)) = parse_dns_question(&query) else {
        return;
    };

    state.stats.total.fetch_add(1, Ordering::Relaxed); // [M] Tăng tổng số truy vấn tiếp nhận

    // 1. Kiểm tra danh sách chặn quảng cáo
    if is_blocked(&domain, &state.blocklist) { // [M]
        state.stats.blocked.fetch_add(1, Ordering::Relaxed); // [M]
        let sinkhole_pkt = build_sinkhole_response(&query, qtype, question_end);
        let _ = server_sock.send_to(&sinkhole_pkt, client_addr).await;
        let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
        let sink_ip = if qtype == 28 { "::" } else { "0.0.0.0" };
        println!(
            "[BLOCKED] {:<6} | {:<30} | -> {:<7} ({:.2} ms) | {}",
            qtype_name(qtype),
            domain,
            sink_ip,
            elapsed_ms,
            state.stats.summary() // [M] In thống kê tỷ lệ chặn ngay trên log
        );
        return;
    }

    // 2. [M] Tra cứu trong bộ nhớ đệm DNS Cache trước khi gửi gói tin ra Internet
    let cache_key = (domain.clone(), qtype);
    let cached_hit = {
        let now = Instant::now();
        let guard = state.cache.read().await;
        guard.get(&cache_key).and_then(|entry| {
            if now < entry.expires_at {
                let mut pkt = entry.response.clone();
                if pkt.len() >= 2 {
                    // Ghi đè 2 byte Transaction ID khớp với gói hỏi mới của client
                    pkt[0..2].copy_from_slice(&tx_id.to_be_bytes());
                }
                let rem_ttl = entry.expires_at.saturating_duration_since(now).as_secs();
                Some((pkt, rem_ttl))
            } else {
                None
            }
        })
    };

    if let Some((cached_pkt, rem_ttl)) = cached_hit { // [M] Trả lời tức thì từ RAM (< 1ms)
        state.stats.cached.fetch_add(1, Ordering::Relaxed);
        let _ = server_sock.send_to(&cached_pkt, client_addr).await;
        let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
        println!(
            "[CACHE]   {:<6} | {:<30} | TTL {:>4}s ({:.2} ms) | {}",
            qtype_name(qtype),
            domain,
            rem_ttl,
            elapsed_ms,
            state.stats.summary()
        );
        return;
    }

    // 3. Chuyển tiếp ra máy chủ DNS sạch và lưu kết quả vào Cache theo TTL
    for upstream in UPSTREAMS {
        if let Ok(response) = forward_to_upstream(&query, upstream).await {
            let ttl_secs = extract_min_ttl(&response, question_end)
                .map(|t| t.clamp(10, 3600))
                .unwrap_or(60); // [M] Lấy TTL thật từ gói tin (kẹp trong 10s..3600s)

            {
                let mut guard = state.cache.write().await; // [M] Lưu bản ghi mới vào Cache
                if guard.len() >= MAX_CACHE_ENTRIES {
                    let now = Instant::now();
                    guard.retain(|_, v| v.expires_at > now); // Dọn trước các bản ghi đã hết hạn
                }
                guard.insert(
                    cache_key,
                    CacheEntry {
                        response: response.clone(),
                        expires_at: Instant::now() + Duration::from_secs(u64::from(ttl_secs)),
                    },
                );
            }

            state.stats.forwarded.fetch_add(1, Ordering::Relaxed); // [M]
            let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
            println!(
                "[FORWARD] {:<6} | {:<30} | {} (TTL {}s, {:.1} ms) | {}",
                qtype_name(qtype),
                domain,
                upstream,
                ttl_secs,
                elapsed_ms,
                state.stats.summary() // [M]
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

    let blocklist = load_blocklist(BLOCKLIST_FILE);
    let count = blocklist.len();
    let state = Arc::new(ProxyState { // [M] Đóng gói toàn bộ trạng thái dùng chung vào Arc
        blocklist,
        cache: RwLock::new(HashMap::new()),
        stats: DnsStats::new(),
    });

    let socket = Arc::new(UdpSocket::bind(&bind_addr).await?);

    println!("[MINI-PIHOLE] DNS Server dang chay tai udp://{bind_addr}");
    println!("[MINI-PIHOLE] Da nap {count} ten mien chan tu '{BLOCKLIST_FILE}'");
    println!("[MINI-PIHOLE] DNS Cache + Thong ke da san sang | Upstream: {:?}\n", UPSTREAMS);

    let mut buf = [0_u8; 4096];

    loop {
        let (len, client_addr) = socket.recv_from(&mut buf).await?;
        let packet = buf[..len].to_vec();
        let sock_clone = Arc::clone(&socket);
        let state_clone = Arc::clone(&state); // [M]

        tokio::spawn(async move {
            handle_dns_request(sock_clone, state_clone, client_addr, packet).await; // [M]
        });
    }
}

// 2. Chạy và kiểm tra
// Khởi chạy mini-pihole ở Terminal 1:
// cargo run
// Mở Terminal 2 và gửi lặp lại truy vấn DNS để kiểm tra tốc độ RAM Cache + tỷ lệ chặn:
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

// Test-MiniPihole "rust-lang.org"       # Lan 1: [FORWARD] (~20-60 ms tu 1.1.1.1)
// Test-MiniPihole "rust-lang.org"       # Lan 2: [CACHE] (< 0.5 ms tu RAM)
// Test-MiniPihole "ad.doubleclick.net"  # [BLOCKED] -> 0.0.0.0 (cap nhat ty le % chan)
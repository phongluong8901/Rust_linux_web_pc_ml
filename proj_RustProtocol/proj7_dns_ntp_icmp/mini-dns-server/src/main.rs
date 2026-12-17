// Sang Bước 2 của mini-dns-server: bổ sung DNS Response Cache theo TTL — tự động trích xuất TTL nhỏ nhất từ phần Answer của gói phản hồi Upstream (1.1.1.1), lưu vào bộ nhớ RAM; khi có truy vấn lặp lại, Server trả về ngay (0ms) kèm ghi đè đúng Transaction ID mới và trừ dần TTL thực tế trong từng bản ghi Answer.

use bytes::{BufMut, BytesMut};
use std::collections::HashMap;
use std::env;
use std::error::Error;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant}; // [M] Theo dõi thời điểm lưu cache để tính TTL còn lại
use tokio::net::UdpSocket;
use tokio::sync::RwLock; // [M] Khóa đọc/ghi an toàn cho bảng DNS Cache dùng chung

const TYPE_A: u16 = 1;
const CLASS_IN: u16 = 1;
const UPSTREAM_DNS: &str = "1.1.1.1:53";

#[derive(Debug, Clone)]
struct DnsHeader {
    id: u16,
    flags: u16,
    qdcount: u16,
    ancount: u16,
    nscount: u16,
    arcount: u16,
}

impl DnsHeader {
    fn parse(buf: &[u8]) -> Result<Self, String> {
        if buf.len() < 12 {
            return Err("Goi DNS qua ngan (< 12 byte header)".to_string());
        }
        Ok(Self {
            id: u16::from_be_bytes([buf[0], buf[1]]),
            flags: u16::from_be_bytes([buf[2], buf[3]]),
            qdcount: u16::from_be_bytes([buf[4], buf[5]]),
            ancount: u16::from_be_bytes([buf[6], buf[7]]),
            nscount: u16::from_be_bytes([buf[8], buf[9]]),
            arcount: u16::from_be_bytes([buf[10], buf[11]]),
        })
    }

    fn encode(&self, out: &mut BytesMut) {
        out.put_u16(self.id);
        out.put_u16(self.flags);
        out.put_u16(self.qdcount);
        out.put_u16(self.ancount);
        out.put_u16(self.nscount);
        out.put_u16(self.arcount);
    }
}

#[derive(Debug, Clone)]
struct DnsQuestion {
    qname: String,
    qtype: u16,
    qclass: u16,
}

fn read_qname(buf: &[u8], pos: &mut usize) -> Result<String, String> {
    let mut labels = Vec::new();
    let mut cursor = *pos;
    let mut jumped = false;
    let mut jumps = 0;

    loop {
        if cursor >= buf.len() {
            return Err("Vuot qua kich thuoc goi tin khi doc QNAME".to_string());
        }
        let len = buf[cursor];

        if (len & 0xC0) == 0xC0 {
            if cursor + 1 >= buf.len() {
                return Err("Con tro nen QNAME bi cat cut".to_string());
            }
            if !jumped {
                *pos = cursor + 2;
                jumped = true;
            }
            let offset = (((len & 0x3F) as usize) << 8) | (buf[cursor + 1] as usize);
            cursor = offset;
            jumps += 1;
            if jumps > 10 {
                return Err("Phat hien vong lap con tro nen DNS".to_string());
            }
            continue;
        }

        if len == 0 {
            if !jumped {
                *pos = cursor + 1;
            }
            break;
        }

        cursor += 1;
        let end = cursor + len as usize;
        if end > buf.len() {
            return Err("Nhan (label) QNAME bi cat cut".to_string());
        }
        labels.push(String::from_utf8_lossy(&buf[cursor..end]).to_string());
        cursor = end;
    }

    Ok(labels.join("."))
}

fn write_qname(name: &str, out: &mut BytesMut) {
    for label in name.split('.').filter(|s| !s.is_empty()) {
        out.put_u8(label.len() as u8);
        out.put_slice(label.as_bytes());
    }
    out.put_u8(0);
}

fn parse_first_question(buf: &[u8]) -> Result<(DnsQuestion, usize), String> {
    let mut pos = 12;
    let qname = read_qname(buf, &mut pos)?;
    if pos + 4 > buf.len() {
        return Err("Thieu QTYPE/QCLASS trong Question".to_string());
    }
    let qtype = u16::from_be_bytes([buf[pos], buf[pos + 1]]);
    let qclass = u16::from_be_bytes([buf[pos + 2], buf[pos + 3]]);
    pos += 4;
    Ok((DnsQuestion { qname, qtype, qclass }, pos))
}

fn build_local_a_response(req_header: &DnsHeader, q: &DnsQuestion, ip: Ipv4Addr, ttl: u32) -> Vec<u8> {
    let mut out = BytesMut::with_capacity(64);
    let rd = req_header.flags & 0x0100;
    let resp_header = DnsHeader {
        id: req_header.id,
        flags: 0x8480 | rd,
        qdcount: 1,
        ancount: 1,
        nscount: 0,
        arcount: 0,
    };
    resp_header.encode(&mut out);

    write_qname(&q.qname, &mut out);
    out.put_u16(q.qtype);
    out.put_u16(q.qclass);

    out.put_u16(0xC00C);
    out.put_u16(TYPE_A);
    out.put_u16(CLASS_IN);
    out.put_u32(ttl);
    out.put_u16(4);
    out.put_slice(&ip.octets());

    out.to_vec()
}

// [M] Một mục lưu trong DNS Cache: chứa nguyên gói phản hồi nhị phân, mốc lưu và TTL nhỏ nhất
#[derive(Clone)]
struct CacheEntry { // [M]
    raw_packet: Vec<u8>, // [M]
    inserted_at: Instant, // [M]
    min_ttl: u32, // [M]
} // [M]

type DnsCache = Arc<RwLock<HashMap<(String, u16), CacheEntry>>>; // [M] Key = (domain, qtype)

// [M] Quét toàn bộ Answer Section trong gói phản hồi Upstream để tìm TTL nhỏ nhất (> 0)
fn extract_min_ttl(resp: &[u8]) -> Option<u32> { // [M]
    let header = DnsHeader::parse(resp).ok()?; // [M]
    // Chỉ cache khi RCODE = 0 (NoError) và có ít nhất 1 Answer
    if (header.flags & 0x000F) != 0 || header.ancount == 0 { // [M]
        return None; // [M]
    } // [M]

    let (_, mut pos) = parse_first_question(resp).ok()?; // [M]
    let mut min_ttl = u32::MAX; // [M]

    for _ in 0..header.ancount { // [M]
        read_qname(resp, &mut pos).ok()?; // [M]
        if pos + 10 > resp.len() { // [M]
            return None; // [M]
        } // [M]
        let ttl = u32::from_be_bytes([resp[pos + 4], resp[pos + 5], resp[pos + 6], resp[pos + 7]]); // [M]
        let rdlen = u16::from_be_bytes([resp[pos + 8], resp[pos + 9]]) as usize; // [M]
        min_ttl = min_ttl.min(ttl); // [M]
        pos += 10 + rdlen; // [M]
    } // [M]

    if min_ttl == u32::MAX || min_ttl == 0 { // [M]
        None // [M]
    } else { // [M]
        Some(min_ttl) // [M]
    } // [M]
} // [M]

// [M] Vá gói tin lấy từ Cache: ghi đè Transaction ID của Client mới và trừ đi số giây đã trôi qua trong mỗi TTL
fn patch_cached_response(raw: &[u8], new_id: u16, elapsed_secs: u32) -> Vec<u8> { // [M]
    let mut out = raw.to_vec(); // [M]
    if out.len() < 12 { // [M]
        return out; // [M]
    } // [M]

    // 1. Ghi đè 2 byte đầu tiên bằng Transaction ID của truy vấn hiện tại
    let id_bytes = new_id.to_be_bytes(); // [M]
    out[0] = id_bytes[0]; // [M]
    out[1] = id_bytes[1]; // [M]

    // 2. Giảm dần trường TTL (4 byte) của từng Answer Record cho đúng thời gian thực
    let Ok(header) = DnsHeader::parse(&out) else { // [M]
        return out; // [M]
    }; // [M]
    let Ok((_, mut pos)) = parse_first_question(&out) else { // [M]
        return out; // [M]
    }; // [M]

    for _ in 0..header.ancount { // [M]
        if read_qname(&out, &mut pos).is_err() || pos + 10 > out.len() { // [M]
            break; // [M]
        } // [M]
        let orig_ttl = u32::from_be_bytes([out[pos + 4], out[pos + 5], out[pos + 6], out[pos + 7]]); // [M]
        let new_ttl = orig_ttl.saturating_sub(elapsed_secs).to_be_bytes(); // [M]
        out[pos + 4..pos + 8].copy_from_slice(&new_ttl); // [M]
        let rdlen = u16::from_be_bytes([out[pos + 8], out[pos + 9]]) as usize; // [M]
        pos += 10 + rdlen; // [M]
    } // [M]

    out // [M]
} // [M]

async fn forward_to_upstream(raw_query: &[u8]) -> Result<Vec<u8>, Box<dyn Error + Send + Sync>> {
    let sock = UdpSocket::bind("0.0.0.0:0").await?;
    sock.send_to(raw_query, UPSTREAM_DNS).await?;

    let mut resp_buf = [0u8; 4096];
    let (n, _) = tokio::time::timeout(Duration::from_secs(3), sock.recv_from(&mut resp_buf))
        .await
        .map_err(|_| "Timeout khi cho phan hoi tu Upstream DNS")??;
    Ok(resp_buf[..n].to_vec())
}

async fn run_server(bind_addr: SocketAddr) -> Result<(), Box<dyn Error>> {
    let socket = Arc::new(UdpSocket::bind(bind_addr).await?);

    let mut zones = HashMap::new();
    zones.insert("robot.lan".to_string(), Ipv4Addr::new(192, 168, 1, 100));
    zones.insert("orangepi.lan".to_string(), Ipv4Addr::new(192, 168, 1, 50));
    zones.insert("my.local".to_string(), Ipv4Addr::new(127, 0, 0, 1));
    let local_zones = Arc::new(zones);

    let cache: DnsCache = Arc::new(RwLock::new(HashMap::new())); // [M] Khởi tạo bảng DNS Cache

    println!("[MINI-DNS SERVER] Dang lang nghe UDP tai {bind_addr} (TTL Cache: ON)"); // [M]
    println!("  Upstream Forwarder : {UPSTREAM_DNS}");
    println!("  Local Zone (A)     : robot.lan, orangepi.lan, my.local\n");

    let mut buf = [0u8; 4096];
    loop {
        let (n, peer) = socket.recv_from(&mut buf).await?;
        let packet = buf[..n].to_vec();
        let sock_ref = Arc::clone(&socket);
        let zones_ref = Arc::clone(&local_zones);
        let cache_ref = Arc::clone(&cache); // [M]

        tokio::spawn(async move {
            let Ok(header) = DnsHeader::parse(&packet) else {
                return;
            };
            let Ok((question, _)) = parse_first_question(&packet) else {
                return;
            };

            let domain = question.qname.to_lowercase();
            // 1. Kiểm tra Local Zone trước
            if question.qtype == TYPE_A {
                if let Some(&ip) = zones_ref.get(&domain) {
                    println!("[LOCAL  <- {peer}] {domain} (A) -> {ip}");
                    let resp = build_local_a_response(&header, &question, ip, 60);
                    let _ = sock_ref.send_to(&resp, peer).await;
                    return;
                }
            }

            // 2. [M] Kiểm tra DNS Cache theo (domain, qtype)
            let cache_key = (domain.clone(), question.qtype); // [M]
            let cached_hit = { // [M]
                let map = cache_ref.read().await; // [M]
                map.get(&cache_key).and_then(|entry| { // [M]
                    let elapsed = entry.inserted_at.elapsed().as_secs() as u32; // [M]
                    if elapsed < entry.min_ttl { // [M] Còn hạn TTL -> Cache Hit
                        Some((
                            patch_cached_response(&entry.raw_packet, header.id, elapsed),
                            entry.min_ttl - elapsed,
                        ))
                    } else { // [M] Đã hết hạn
                        None // [M]
                    } // [M]
                }) // [M]
            }; // [M]

            if let Some((resp, rem_ttl)) = cached_hit { // [M]
                println!("[CACHE  <- {peer}] HIT {domain} (type={}) | TTL con lai: {rem_ttl}s", question.qtype); // [M]
                let _ = sock_ref.send_to(&resp, peer).await; // [M]
                return; // [M]
            } // [M]

            // 3. Cache Miss -> Forward lên 1.1.1.1:53 và lưu kết quả vào Cache
            println!("[FWD    <- {peer}] MISS {domain} (type={}) -> {UPSTREAM_DNS}", question.qtype);
            match forward_to_upstream(&packet).await {
                Ok(resp) => {
                    if let Some(min_ttl) = extract_min_ttl(&resp) { // [M]
                        cache_ref.write().await.insert( // [M]
                            cache_key,
                            CacheEntry {
                                raw_packet: resp.clone(),
                                inserted_at: Instant::now(),
                                min_ttl,
                            },
                        );
                        println!("[CACHE  -> SAVE] Luu '{domain}' voi TTL={min_ttl}s"); // [M]
                    } // [M]
                    let _ = sock_ref.send_to(&resp, peer).await;
                }
                Err(e) => eprintln!("[FWD ERR] {domain}: {e}"),
            }
        });
    }
}

async fn run_client_query(server_addr: SocketAddr, domain: &str) -> Result<(), Box<dyn Error>> {
    let mut req = BytesMut::with_capacity(64);
    let header = DnsHeader {
        id: 0xABCD,
        flags: 0x0100,
        qdcount: 1,
        ancount: 0,
        nscount: 0,
        arcount: 0,
    };
    header.encode(&mut req);
    write_qname(domain, &mut req);
    req.put_u16(TYPE_A);
    req.put_u16(CLASS_IN);

    let sock = UdpSocket::bind("0.0.0.0:0").await?;
    let start = Instant::now(); // [M] Đo thời gian phản hồi để so sánh Cache Miss vs Cache Hit
    sock.send_to(&req, server_addr).await?;

    let mut buf = [0u8; 4096];
    let (n, _) = tokio::time::timeout(Duration::from_secs(3), sock.recv_from(&mut buf)).await??;
    let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0; // [M]
    let resp = &buf[..n];

    let resp_header = DnsHeader::parse(resp)?;
    let (_, mut pos) = parse_first_question(resp)?;

    println!(
        "[DNS CLIENT <- {server_addr}] Domain: {domain} | Answers: {} | {:.2} ms", // [M]
        resp_header.ancount, elapsed_ms
    );

    for _ in 0..resp_header.ancount {
        let name = read_qname(resp, &mut pos)?;
        if pos + 10 > resp.len() {
            break;
        }
        let rtype = u16::from_be_bytes([resp[pos], resp[pos + 1]]);
        let ttl = u32::from_be_bytes([resp[pos + 4], resp[pos + 5], resp[pos + 6], resp[pos + 7]]);
        let rdlen = u16::from_be_bytes([resp[pos + 8], resp[pos + 9]]) as usize;
        pos += 10;

        if pos + rdlen > resp.len() {
            break;
        }
        if rtype == TYPE_A && rdlen == 4 {
            let ip = Ipv4Addr::new(resp[pos], resp[pos + 1], resp[pos + 2], resp[pos + 3]);
            println!("  -> {name} | A = {ip} | TTL = {ttl}s");
        } else {
            println!("  -> {name} | TYPE = {rtype} | TTL = {ttl}s | ({rdlen} byte)");
        }
        pos += rdlen;
    }

    Ok(())
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = env::args().skip(1).collect();
    let mode = args.first().map(String::as_str).unwrap_or("server");

    match mode {
        "server" => {
            let addr: SocketAddr = args
                .get(1)
                .map(String::as_str)
                .unwrap_or("127.0.0.1:15353")
                .parse()?;
            run_server(addr).await?;
        }
        "query" => {
            let domain = args.get(1).map(String::as_str).unwrap_or("example.com");
            let server: SocketAddr = args
                .get(2)
                .map(String::as_str)
                .unwrap_or("127.0.0.1:15353")
                .parse()?;
            run_client_query(server, domain).await?;
        }
        _ => {
            println!("Cach dung:");
            println!("  1) Chay DNS Server : cargo run -- server [127.0.0.1:15353]");
            println!("  2) Truy van thu    : cargo run -- query <domain> [127.0.0.1:15353]");
        }
    }

    Ok(())
}

// 2. Chạy và kiểm chứng Cache Miss vs Cache Hit
// Terminal 1 (Chạy Mini DNS Server):
// cargo run -- server
// Terminal 2 (Gọi 2 lần cùng 1 tên miền cách nhau 3 giây):
// # Lần 1: Cache MISS -> forward lên 1.1.1.1 (~15-30 ms)
// cargo run -- query github.com

// Start-Sleep -Seconds 3

// # Lần 2: Cache HIT -> trả về dưới 1 ms và TTL giảm đúng 3 giây!
// cargo run -- query github.com

use bytes::{BufMut, BytesMut}; // Đóng gói các trường u16/u32 Big-Endian chuẩn mạng vào bộ đệm
use std::collections::HashMap; // Lưu bảng ánh xạ tên miền nội bộ (Local Zone)
use std::env; // Đọc tham số dòng lệnh (server / query)
use std::error::Error; // Kiểu lỗi tổng quát Box<dyn Error>
use std::net::{Ipv4Addr, SocketAddr}; // Địa chỉ IPv4 và UDP SocketAddr
use std::sync::Arc; // Chia sẻ bảng Local Zone giữa các task xử lý gói UDP
use std::time::Duration; // Đặt timeout khi forward lên upstream DNS (1.1.1.1)
use tokio::net::UdpSocket; // Socket UDP bất đồng bộ

const TYPE_A: u16 = 1;    // Bản ghi địa chỉ IPv4
const CLASS_IN: u16 = 1;  // Lớp Internet (IN)
const UPSTREAM_DNS: &str = "1.1.1.1:53"; // Máy chủ DNS chuyển tiếp (Cloudflare)

// Header chuẩn 12 byte của mọi gói tin DNS (RFC 1035 Section 4.1.1)
#[derive(Debug, Clone)]
struct DnsHeader {
    id: u16,      // Transaction ID: khớp cặp Request <-> Response
    flags: u16,   // QR(1) | Opcode(4) | AA(1) | TC(1) | RD(1) | RA(1) | Z(3) | RCODE(4)
    qdcount: u16, // Số lượng câu hỏi (Question)
    ancount: u16, // Số lượng câu trả lời (Answer)
    nscount: u16, // Số lượng bản ghi Authority
    arcount: u16, // Số lượng bản ghi Additional
}

impl DnsHeader {
    // Giải mã 12 byte đầu tiên của gói UDP thành DnsHeader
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

    // Mã hóa DnsHeader thành đúng 12 byte Big-Endian
    fn encode(&self, out: &mut BytesMut) {
        out.put_u16(self.id);
        out.put_u16(self.flags);
        out.put_u16(self.qdcount);
        out.put_u16(self.ancount);
        out.put_u16(self.nscount);
        out.put_u16(self.arcount);
    }
}

// Câu hỏi DNS trong phần Question Section
#[derive(Debug, Clone)]
struct DnsQuestion {
    qname: String, // Tên miền đã giải mã (vd: "example.com")
    qtype: u16,    // Loại bản ghi cần hỏi (vd: 1 = A, 28 = AAAA)
    qclass: u16,   // Lớp truy vấn (thường là 1 = IN)
}

// Giải mã tên miền từ gói DNS, hỗ trợ cả cơ chế nén nhãn (Label Compression 0xC0) theo RFC 1035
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

        // 2 bit cao nhất là 11 (0xC0) -> đây là con trỏ nén 14-bit trỏ về offset trước đó trong gói
        if (len & 0xC0) == 0xC0 {
            if cursor + 1 >= buf.len() {
                return Err("Con tro nen QNAME bi cat cut".to_string());
            }
            if !jumped {
                *pos = cursor + 2; // Con trỏ gốc chỉ tiến 2 byte qua pointer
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

        // Byte 0x00 đánh dấu kết thúc tên miền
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

// Mã hóa tên miền dạng "example.com" -> [7]example[3]com[0]
fn write_qname(name: &str, out: &mut BytesMut) {
    for label in name.split('.').filter(|s| !s.is_empty()) {
        out.put_u8(label.len() as u8);
        out.put_slice(label.as_bytes());
    }
    out.put_u8(0); // Byte kết thúc
}

// Đọc Question đầu tiên (bắt đầu từ byte thứ 12)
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

// Dựng gói phản hồi DNS hoàn chỉnh cho 1 bản ghi A nội bộ (sử dụng con trỏ nén 0xC00C)
fn build_local_a_response(req_header: &DnsHeader, q: &DnsQuestion, ip: Ipv4Addr, ttl: u32) -> Vec<u8> {
    let mut out = BytesMut::with_capacity(64);

    // Giữ lại bit RD (bit 8) từ Request, bật QR=1 (Response), AA=1 (Authoritative), RA=1
    let rd = req_header.flags & 0x0100;
    let resp_header = DnsHeader {
        id: req_header.id,
        flags: 0x8480 | rd, // QR=1, AA=1, RA=1, RCODE=0 (NoError)
        qdcount: 1,
        ancount: 1,
        nscount: 0,
        arcount: 0,
    };
    resp_header.encode(&mut out);

    // Phần Question (lặp lại đúng câu hỏi từ Client)
    write_qname(&q.qname, &mut out);
    out.put_u16(q.qtype);
    out.put_u16(q.qclass);

    // Phần Answer (Resource Record):
    out.put_u16(0xC00C); // Con trỏ nén trỏ về offset 12 (vị trí QNAME trong Question)
    out.put_u16(TYPE_A);
    out.put_u16(CLASS_IN);
    out.put_u32(ttl);
    out.put_u16(4); // RDLENGTH = 4 byte cho IPv4
    out.put_slice(&ip.octets());

    out.to_vec()
}

// Chuyển tiếp nguyên vẹn gói truy vấn UDP lên Upstream DNS (1.1.1.1:53) và chờ phản hồi
async fn forward_to_upstream(raw_query: &[u8]) -> Result<Vec<u8>, Box<dyn Error + Send + Sync>> {
    let sock = UdpSocket::bind("0.0.0.0:0").await?;
    sock.send_to(raw_query, UPSTREAM_DNS).await?;

    let mut resp_buf = [0u8; 4096];
    let (n, _) = tokio::time::timeout(Duration::from_secs(3), sock.recv_from(&mut resp_buf))
        .await
        .map_err(|_| "Timeout khi cho phan hoi tu Upstream DNS")??;
    Ok(resp_buf[..n].to_vec())
}

// Chạy Mini DNS Server lắng nghe UDP
async fn run_server(bind_addr: SocketAddr) -> Result<(), Box<dyn Error>> {
    let socket = Arc::new(UdpSocket::bind(bind_addr).await?);

    // Bảng Local Zone: các tên miền nội bộ tự phân giải ngay không cần ra Internet
    let mut zones = HashMap::new();
    zones.insert("robot.lan".to_string(), Ipv4Addr::new(192, 168, 1, 100));
    zones.insert("orangepi.lan".to_string(), Ipv4Addr::new(192, 168, 1, 50));
    zones.insert("my.local".to_string(), Ipv4Addr::new(127, 0, 0, 1));
    let local_zones = Arc::new(zones);

    println!("[MINI-DNS SERVER] Dang lang nghe UDP tai {bind_addr}");
    println!("  Upstream Forwarder : {UPSTREAM_DNS}");
    println!("  Local Zone (A)     : robot.lan, orangepi.lan, my.local\n");

    let mut buf = [0u8; 4096];
    loop {
        let (n, peer) = socket.recv_from(&mut buf).await?;
        let packet = buf[..n].to_vec();
        let sock_ref = Arc::clone(&socket);
        let zones_ref = Arc::clone(&local_zones);

        tokio::spawn(async move {
            let Ok(header) = DnsHeader::parse(&packet) else {
                return;
            };
            let Ok((question, _)) = parse_first_question(&packet) else {
                return;
            };

            let domain = question.qname.to_lowercase();
            // 1. Nếu là truy vấn A khớp Local Zone -> trả lời trực tiếp
            if question.qtype == TYPE_A {
                if let Some(&ip) = zones_ref.get(&domain) {
                    println!("[LOCAL  <- {peer}] {domain} (A) -> {ip}");
                    let resp = build_local_a_response(&header, &question, ip, 60);
                    let _ = sock_ref.send_to(&resp, peer).await;
                    return;
                }
            }

            // 2. Các tên miền khác -> Forward lên 1.1.1.1:53
            println!("[FWD    <- {peer}] {domain} (type={}) -> {UPSTREAM_DNS}", question.qtype);
            match forward_to_upstream(&packet).await {
                Ok(resp) => {
                    let _ = sock_ref.send_to(&resp, peer).await;
                }
                Err(e) => eprintln!("[FWD ERR] {domain}: {e}"),
            }
        });
    }
}

// Client CLI tích hợp: tự dựng gói DNS Query (A), gửi tới Server và giải mã toàn bộ Answer trả về
async fn run_client_query(server_addr: SocketAddr, domain: &str) -> Result<(), Box<dyn Error>> {
    let mut req = BytesMut::with_capacity(64);
    let header = DnsHeader {
        id: 0xABCD,
        flags: 0x0100, // Standard Query + Recursion Desired (RD=1)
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
    sock.send_to(&req, server_addr).await?;

    let mut buf = [0u8; 4096];
    let (n, _) = tokio::time::timeout(Duration::from_secs(3), sock.recv_from(&mut buf)).await??;
    let resp = &buf[..n];

    let resp_header = DnsHeader::parse(resp)?;
    let (_, mut pos) = parse_first_question(resp)?;

    println!(
        "[DNS CLIENT <- {server_addr}] Domain: {domain} | Answers: {} | RCODE: {}",
        resp_header.ancount,
        resp_header.flags & 0x000F
    );

    // Duyệt và giải mã từng bản ghi Answer trong gói phản hồi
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
    let default_addr: SocketAddr = "127.0.0.1:15353".parse()?;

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

// 4. Chạy và kiểm tra trên 2 cửa sổ PowerShell
// Terminal 1 (Chạy Mini DNS Server trên cổng 15353):
// cargo run -- server
// Terminal 2 (Test phân giải cả Local Zone lẫn tên miền Internet qua 1.1.1.1):
// # 1. Tên miền nội bộ (trả lời ngay từ Local Zone)
// cargo run -- query orangepi.lan
// cargo run -- query robot.lan

// # 2. Tên miền thật trên Internet (Forward lên 1.1.1.1:53 và giải nén Label Compression)
// cargo run -- query google.com
// cargo run -- query github.com
// (Nếu muốn test bằng nslookup có sẵn của Windows, chạy: nslookup -port=15353 orangepi.lan 127.0.0.1.)

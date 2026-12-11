// Sang Bước 4 (Bước cuối của net-sentry và trọn bộ 4 project): Phát hiện Port Scan (TCP SYN Scan) theo cửa sổ trượt & Xuất cảnh báo JSONL (net_sentry_alerts.jsonl).

// Cơ chế phát hiện Port Scan:
// Lọc đúng gói thăm dò (SYN thuần): Chỉ bắt các gói TCP có cờ SYN = 1 và ACK = 0 (tcp.flags & 0x12 == 0x02) — đây là dấu hiệu mở kết nối mới hoặc quét cổng (nmap -sS / Test-NetConnection).

// Cửa sổ thời gian trượt (Sliding Window): Với mỗi src_ip, lưu lịch sử (thời_điểm, dst_port) trong vòng 5 giây gần nhất. Nếu một IP bắn SYN tới $\ge 10$ cổng đích khác nhau trong 5 giây $\rightarrow$ kích hoạt cảnh báo PORT_SCAN (kèm cooldown 10 giây để không spam log).

// Ghi nhật ký JSONL: Tự động nối đuôi từng cảnh báo dạng JSON 1 dòng vào file net_sentry_alerts.jsonl (không cần cài thêm crate serde).

use pcap::{Capture, Device, Linktype};
use std::collections::{HashMap, HashSet, VecDeque}; // [MỚI] Lưu cửa sổ trượt (VecDeque) và đếm cổng duy nhất (HashSet)
use std::env;
use std::fmt;
use std::fs::OpenOptions; // [MỚI] Mở file JSONL ở chế độ append
use std::io::Write; // [MỚI] Ghi dòng JSONL xuống đĩa
use std::net::Ipv4Addr;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH}; // [MỚI] Đo cửa sổ trượt & lấy Unix timestamp cho log

const SCAN_WINDOW_SECS: u64 = 5; // [MỚI] Cửa sổ thời gian theo dõi: 5 giây
const SCAN_PORT_THRESHOLD: usize = 10; // [MỚI] Ngưỡng cảnh báo: >= 10 cổng đích khác nhau trong 5 giây
const ALERT_COOLDOWN_SECS: u64 = 10; // [MỚI] Thời gian nghỉ giữa 2 lần báo động cho cùng 1 IP nguồn
const ALERT_LOG_PATH: &str = "net_sentry_alerts.jsonl"; // [MỚI] File xuất cảnh báo chuẩn JSONL

// =========================================================================
// KHỐI 1: ETHERNET HEADER (TẦNG 2)
// =========================================================================
#[allow(dead_code)]
struct MacAddr([u8; 6]);

impl fmt::Display for MacAddr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let b = &self.0;
        write!(
            f,
            "{:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}",
            b[0], b[1], b[2], b[3], b[4], b[5]
        )
    }
}

#[allow(dead_code)]
struct EthernetFrame<'a> {
    dst_mac: MacAddr,
    src_mac: MacAddr,
    ethertype: u16,
    payload: &'a [u8],
}

impl<'a> EthernetFrame<'a> {
    fn parse(raw: &'a [u8]) -> Option<Self> {
        if raw.len() < 14 {
            return None;
        }
        let mut dst = [0u8; 6];
        dst.copy_from_slice(&raw[0..6]);
        let mut src = [0u8; 6];
        src.copy_from_slice(&raw[6..12]);
        let ethertype = u16::from_be_bytes([raw[12], raw[13]]);

        Some(EthernetFrame {
            dst_mac: MacAddr(dst),
            src_mac: MacAddr(src),
            ethertype,
            payload: &raw[14..],
        })
    }
}

// =========================================================================
// KHỐI 2: IPV4 HEADER (TẦNG 3)
// =========================================================================
struct Ipv4Packet<'a> {
    ttl: u8,
    protocol: u8,
    src_ip: Ipv4Addr,
    dst_ip: Ipv4Addr,
    payload: &'a [u8],
}

impl<'a> Ipv4Packet<'a> {
    fn parse(raw: &'a [u8]) -> Option<Self> {
        if raw.len() < 20 {
            return None;
        }
        if (raw[0] >> 4) != 4 {
            return None;
        }
        let ihl = ((raw[0] & 0x0F) as usize) * 4;
        if ihl < 20 || ihl > raw.len() {
            return None;
        }

        let total_len = u16::from_be_bytes([raw[2], raw[3]]) as usize;
        let end = total_len.min(raw.len());
        if end < ihl {
            return None;
        }

        Some(Ipv4Packet {
            ttl: raw[8],
            protocol: raw[9],
            src_ip: Ipv4Addr::new(raw[12], raw[13], raw[14], raw[15]),
            dst_ip: Ipv4Addr::new(raw[16], raw[17], raw[18], raw[19]),
            payload: &raw[ihl..end],
        })
    }
}

// =========================================================================
// KHỐI 3: TCP, UDP & DNS PARSER (TẦNG 4 & TẦNG 7)
// =========================================================================
struct TcpSegment<'a> {
    src_port: u16,
    dst_port: u16,
    flags: u8,
    #[allow(dead_code)]
    payload: &'a [u8],
}

impl<'a> TcpSegment<'a> {
    fn parse(raw: &'a [u8]) -> Option<Self> {
        if raw.len() < 20 {
            return None;
        }
        let src_port = u16::from_be_bytes([raw[0], raw[1]]);
        let dst_port = u16::from_be_bytes([raw[2], raw[3]]);
        let data_offset = ((raw[12] >> 4) as usize) * 4;
        if data_offset < 20 || data_offset > raw.len() {
            return None;
        }
        Some(TcpSegment {
            src_port,
            dst_port,
            flags: raw[13],
            payload: &raw[data_offset..],
        })
    }

    // [MỚI] Kiểm tra gói SYN thuần (SYN = 1, ACK = 0) -> dấu hiệu khởi tạo kết nối / quét cổng
    fn is_syn_only(&self) -> bool {
        (self.flags & 0x12) == 0x02
    }

    fn flags_str(&self) -> String {
        let mut names = Vec::new();
        if self.flags & 0x02 != 0 {
            names.push("SYN");
        }
        if self.flags & 0x10 != 0 {
            names.push("ACK");
        }
        if self.flags & 0x01 != 0 {
            names.push("FIN");
        }
        if self.flags & 0x04 != 0 {
            names.push("RST");
        }
        if self.flags & 0x08 != 0 {
            names.push("PSH");
        }
        if names.is_empty() {
            "NONE".to_string()
        } else {
            names.join(",")
        }
    }
}

struct UdpDatagram<'a> {
    src_port: u16,
    dst_port: u16,
    payload: &'a [u8],
}

impl<'a> UdpDatagram<'a> {
    fn parse(raw: &'a [u8]) -> Option<Self> {
        if raw.len() < 8 {
            return None;
        }
        let src_port = u16::from_be_bytes([raw[0], raw[1]]);
        let dst_port = u16::from_be_bytes([raw[2], raw[3]]);
        let udp_len = u16::from_be_bytes([raw[4], raw[5]]) as usize;
        let end = udp_len.min(raw.len());
        if end < 8 {
            return None;
        }
        Some(UdpDatagram {
            src_port,
            dst_port,
            payload: &raw[8..end],
        })
    }
}

struct DnsQuery {
    tx_id: u16,
    is_resp: bool,
    domain: String,
    qtype: u16,
}

impl DnsQuery {
    fn parse(raw: &[u8]) -> Option<Self> {
        if raw.len() < 12 {
            return None;
        }
        let tx_id = u16::from_be_bytes([raw[0], raw[1]]);
        let flags = u16::from_be_bytes([raw[2], raw[3]]);
        let is_resp = (flags & 0x8000) != 0;
        let qdcount = u16::from_be_bytes([raw[4], raw[5]]);
        if qdcount == 0 {
            return None;
        }

        let mut pos = 12;
        let mut labels = Vec::new();
        while pos < raw.len() {
            let len = raw[pos] as usize;
            pos += 1;
            if len == 0 || (len & 0xC0) == 0xC0 {
                break;
            }
            if pos + len > raw.len() {
                return None;
            }
            labels.push(String::from_utf8_lossy(&raw[pos..pos + len]).to_string());
            pos += len;
        }
        if labels.is_empty() || pos + 2 > raw.len() {
            return None;
        }
        let qtype = u16::from_be_bytes([raw[pos], raw[pos + 1]]);
        Some(DnsQuery {
            tx_id,
            is_resp,
            domain: labels.join("."),
            qtype,
        })
    }

    fn qtype_name(&self) -> &'static str {
        match self.qtype {
            1 => "A",
            2 => "NS",
            5 => "CNAME",
            15 => "MX",
            16 => "TXT",
            28 => "AAAA",
            65 => "HTTPS",
            _ => "OTHER",
        }
    }
}

// =========================================================================
// KHỐI 4 [MỚI]: BỘ PHÁT HIỆN PORT SCAN (SLIDING WINDOW) & GHI LOG JSONL
// =========================================================================
struct PortScanDetector {
    // Key = IP nguồn; Value = hàng đợi các sự kiện (thời_điểm, cổng_đích) trong cửa sổ 5 giây
    history: HashMap<Ipv4Addr, VecDeque<(Instant, u16)>>,
    // Key = IP nguồn; Value = mốc thời gian phát cảnh báo gần nhất (chống spam log)
    last_alert: HashMap<Ipv4Addr, Instant>,
}

impl PortScanDetector {
    fn new() -> Self {
        Self {
            history: HashMap::new(),
            last_alert: HashMap::new(),
        }
    }

    // [MỚI] Nạp 1 gói TCP SYN vào bộ phát hiện; trả về Some(danh_sách_cổng) nếu vượt ngưỡng Port Scan
    fn record_syn(&mut self, src_ip: Ipv4Addr, dst_port: u16) -> Option<Vec<u16>> {
        let now = Instant::now();
        let window = Duration::from_secs(SCAN_WINDOW_SECS);
        let queue = self.history.entry(src_ip).or_default();

        queue.push_back((now, dst_port));

        // Loại bỏ các sự kiện đã cũ hơn 5 giây ở đầu hàng đợi
        while let Some(&(ts, _)) = queue.front() {
            if now.duration_since(ts) > window {
                queue.pop_front();
            } else {
                break;
            }
        }

        // Đếm số lượng cổng đích DUY NHẤT mà `src_ip` vừa quét trong 5 giây qua
        let unique_ports: HashSet<u16> = queue.iter().map(|&(_, p)| p).collect();
        if unique_ports.len() < SCAN_PORT_THRESHOLD {
            return None;
        }

        // Kiểm tra cooldown: nếu mới báo động IP này chưa quá 10 giây thì bỏ qua
        if let Some(&prev) = self.last_alert.get(&src_ip) {
            if now.duration_since(prev) < Duration::from_secs(ALERT_COOLDOWN_SECS) {
                return None;
            }
        }

        self.last_alert.insert(src_ip, now);
        let mut ports: Vec<u16> = unique_ports.into_iter().collect();
        ports.sort_unstable();
        Some(ports)
    }
}

// [MỚI] Ghi 1 dòng cảnh báo JSONL vào file `net_sentry_alerts.jsonl`
fn append_alert_jsonl(src_ip: Ipv4Addr, dst_ip: Ipv4Addr, ports: &[u16]) {
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);

    let ports_json: Vec<String> = ports.iter().map(|p| p.to_string()).collect();
    let line = format!(
        "{{\"ts\":{},\"severity\":\"HIGH\",\"rule\":\"TCP_SYN_PORT_SCAN\",\"src_ip\":\"{}\",\"dst_ip\":\"{}\",\"unique_ports\":{},\"window_secs\":{},\"sample_ports\":[{}]}}\n",
        ts,
        src_ip,
        dst_ip,
        ports.len(),
        SCAN_WINDOW_SECS,
        ports_json.join(",")
    );

    if let Ok(mut file) = OpenOptions::new()
        .create(true)
        .append(true)
        .open(ALERT_LOG_PATH)
    {
        let _ = file.write_all(line.as_bytes());
    }
}

// =========================================================================
// KHỐI 5 [CẬP NHẬT]: PHÂN TÍCH IPV4 + KÍCH HOẠT CẢNH BÁO PORT SCAN
// =========================================================================
fn inspect_ipv4(raw_ip: &[u8], count: u64, detector: &mut PortScanDetector) {
    let Some(ip) = Ipv4Packet::parse(raw_ip) else {
        return;
    };

    match ip.protocol {
        6 => {
            if let Some(tcp) = TcpSegment::parse(ip.payload) {
                // [MỚI] Nếu là gói SYN thuần -> đưa vào bộ phát hiện Port Scan
                if tcp.is_syn_only() {
                    if let Some(ports) = detector.record_syn(ip.src_ip, tcp.dst_port) {
                        println!(
                            "\n[!!! ALERT: TCP_SYN_PORT_SCAN !!!] {} -> {} | Quet {} cong trong {}s | Ports: {:?}\n",
                            ip.src_ip, ip.dst_ip, ports.len(), SCAN_WINDOW_SECS, ports
                        );
                        append_alert_jsonl(ip.src_ip, ip.dst_ip, &ports);
                    }
                }

                if tcp.flags & (0x02 | 0x01 | 0x04) != 0 {
                    println!(
                        "#{:<6} | TCP  | {:>15}:{:<5} -> {:>15}:{:<5} | Flags: {:<11} | TTL: {:<3}",
                        count,
                        ip.src_ip,
                        tcp.src_port,
                        ip.dst_ip,
                        tcp.dst_port,
                        tcp.flags_str(),
                        ip.ttl
                    );
                }
            }
        }
        17 => {
            if let Some(udp) = UdpDatagram::parse(ip.payload) {
                if udp.dst_port == 53 || udp.src_port == 53 {
                    if let Some(dns) = DnsQuery::parse(udp.payload) {
                        let dir = if dns.is_resp {
                            "DNS RESP "
                        } else {
                            "DNS QUERY"
                        };
                        println!(
                            "#{:<6} | {} | {:>15} -> {:>15} | ID: 0x{:04X} | {:<5} | {}",
                            count,
                            dir,
                            ip.src_ip,
                            ip.dst_ip,
                            dns.tx_id,
                            dns.qtype_name(),
                            dns.domain
                        );
                    }
                }
            }
        }
        _ => {}
    }
}

// =========================================================================
// KHỐI 6: MAIN — MỞ CARD MẠNG & CHẠY MINI-NIDS
// =========================================================================
fn print_devices(devices: &[Device]) {
    println!("Danh sach card mang kha dung tren may:");
    for (idx, dev) in devices.iter().enumerate() {
        let desc = dev.desc.as_deref().unwrap_or("Khong co mo ta");
        let ips: Vec<String> = dev.addresses.iter().map(|a| a.addr.to_string()).collect();
        println!("  [{}] {} | {} | IPs: {:?}", idx, dev.name, desc, ips);
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let devices = Device::list()?;
    if devices.is_empty() {
        eprintln!("Khong tim thay card mang nao!");
        return Ok(());
    }

    let Some(idx_arg) = env::args().nth(1) else {
        print_devices(&devices);
        println!("\nCach chay: cargo run -- <so_thu_tu_card_mang>");
        println!("Vi du    : cargo run -- 4   (card LAN/Internet)");
        println!("         : cargo run -- 5   (card Loopback 127.0.0.1 de test Port Scan)");
        return Ok(());
    };

    let idx: usize = idx_arg.parse()?;
    let device = devices
        .into_iter()
        .nth(idx)
        .ok_or("So thu tu card mang khong hop le!")?;

    println!(
        "[net-sentry] Mini-NIDS dang giam sat: {} ({})",
        device.name,
        device.desc.as_deref().unwrap_or("")
    );
    println!(
        "[net-sentry] Nguong Port Scan: >= {} cong / {}s | Log: {}\n",
        SCAN_PORT_THRESHOLD, SCAN_WINDOW_SECS, ALERT_LOG_PATH
    );

    let mut cap = Capture::from_device(device)?
        .promisc(true)
        .snaplen(65535)
        .timeout(100)
        .open()?;

    let datalink = cap.get_datalink();
    let mut detector = PortScanDetector::new(); // [MỚI] Khởi tạo bộ phát hiện Port Scan
    let mut packet_count: u64 = 0;

    loop {
        match cap.next_packet() {
            Ok(packet) => {
                packet_count += 1;
                if datalink == Linktype::ETHERNET {
                    if let Some(eth) = EthernetFrame::parse(packet.data) {
                        if eth.ethertype == 0x0800 {
                            inspect_ipv4(eth.payload, packet_count, &mut detector);
                        }
                    }
                } else if datalink == Linktype::NULL && packet.data.len() >= 4 {
                    let family = u32::from_ne_bytes(packet.data[0..4].try_into().unwrap());
                    if family == 2 {
                        inspect_ipv4(&packet.data[4..], packet_count, &mut detector);
                    }
                }
            }
            Err(pcap::Error::TimeoutExpired) => continue,
            Err(e) => {
                eprintln!("[net-sentry] Loi doc goi tin: {}", e);
                break;
            }
        }
    }

    Ok(())
}

// Test thực chiến phát hiện Port Scan trên 2 cửa sổ PowerShell:
// Cửa sổ 1 (Bật net-sentry trên card [5] — Loopback 127.0.0.1):

// PowerShell

// cargo run -- 5
// Cửa sổ 2 (Giả lập quét nhanh 15 cổng TCP từ 9001 đến 9015 trên 127.0.0.1):

// PowerShell

// 9001..9015 | ForEach-Object {
//     $c = New-Object System.Net.Sockets.TcpClient
//     $iar = $c.BeginConnect("127.0.0.1", $_, $null, $null)
//     $iar.AsyncWaitHandle.WaitOne(50) | Out-Null
//     $c.Close()
// }
// Kiểm tra kết quả:

// Cửa sổ 1 sẽ lập tức bật dòng [!!! ALERT: TCP_SYN_PORT_SCAN !!!] 127.0.0.1 -> 127.0.0.1 | Quet 10 cong trong 5s.

// Kiểm tra file cảnh báo JSONL vừa ghi xuống đĩa:

// PowerShell

// Get-Content .\net_sentry_alerts.jsonl

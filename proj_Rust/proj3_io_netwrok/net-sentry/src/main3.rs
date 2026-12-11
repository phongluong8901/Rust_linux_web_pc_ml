// Cấu trúc nhị phân của một gói DNS Query (RFC 1035)
// 12 byte đầu (DNS Header):

// Byte 0..2: Transaction ID.

// Byte 2..4: Flags — bit cao nhất (flags & 0x8000) là QR (0 = Query/Hỏi, 1 = Response/Trả lời).

// Byte 4..6: QDCOUNT (số câu hỏi, thường là 1).

// Từ byte 12 trở đi (Question Section):

// QNAME: Chuỗi các nhãn (label) có byte độ dài đứng trước, kết thúc bằng byte 0x00. Ví dụ github.com được mã hóa là: [6] g i t h u b [3] c o m [0].

// QTYPE (2 bytes ngay sau 0x00): Loại bản ghi (1 = A/IPv4, 28 = AAAA/IPv6, 5 = CNAME, 15 = MX, 16 = TXT).

// Sang Bước 3: Tự giải mã gói tin DNS Query (UDP port 53) từ lát cắt byte thô (&[u8]) để xem trực tiếp máy đang phân giải tên miền nào theo thời gian thực.

use pcap::{Capture, Device, Linktype};
use std::env;
use std::fmt;
use std::net::Ipv4Addr;

// =========================================================================
// KHỐI 1: ETHERNET HEADER (TẦNG 2 - 14 BYTES)
// =========================================================================
#[allow(dead_code)] // Tắt cảnh báo chưa dùng dst_mac/src_mac khi chỉ in tầng 3/4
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
        let version = raw[0] >> 4;
        if version != 4 {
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

        let ttl = raw[8];
        let protocol = raw[9];
        let src_ip = Ipv4Addr::new(raw[12], raw[13], raw[14], raw[15]);
        let dst_ip = Ipv4Addr::new(raw[16], raw[17], raw[18], raw[19]);

        Some(Ipv4Packet {
            ttl,
            protocol,
            src_ip,
            dst_ip,
            payload: &raw[ihl..end],
        })
    }
}

// =========================================================================
// KHỐI 3: TCP & UDP HEADER (TẦNG 4)
// =========================================================================
struct TcpSegment<'a> {
    src_port: u16,
    dst_port: u16,
    flags: u8,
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
        let flags = raw[13];

        Some(TcpSegment {
            src_port,
            dst_port,
            flags,
            payload: &raw[data_offset..],
        })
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

// =========================================================================
// KHỐI 4 [MỚI]: DNS QUERY PARSER (TẦNG 7 - UDP PORT 53)
// =========================================================================
struct DnsQuery {
    tx_id: u16,     // [MỚI] Mã định danh phiên hỏi/đáp DNS
    is_resp: bool,  // [MỚI] false = Query (hỏi), true = Response (trả lời)
    domain: String, // [MỚI] Tên miền đã ghép (vd: "github.com")
    qtype: u16,     // [MỚI] Loại bản ghi DNS (1=A, 28=AAAA, 5=CNAME...)
}

impl DnsQuery {
    fn parse(raw: &[u8]) -> Option<Self> {
        if raw.len() < 12 {
            // DNS Header cố định 12 byte
            return None;
        }
        let tx_id = u16::from_be_bytes([raw[0], raw[1]]);
        let flags = u16::from_be_bytes([raw[2], raw[3]]);
        let is_resp = (flags & 0x8000) != 0; // Bit 15 (QR): 0 = Query, 1 = Response
        let qdcount = u16::from_be_bytes([raw[4], raw[5]]);
        if qdcount == 0 {
            return None; // Không có câu hỏi nào trong gói
        }

        // [MỚI] Giải mã QNAME từ byte thứ 12: mỗi nhãn gồm [1 byte độ dài] + [n byte ký tự]
        let mut pos = 12;
        let mut labels = Vec::new();

        while pos < raw.len() {
            let len = raw[pos] as usize;
            pos += 1;

            if len == 0 {
                break; // Byte 0x00 đánh dấu kết thúc tên miền
            }
            if (len & 0xC0) == 0xC0 {
                // Con trỏ nén DNS (DNS Compression Pointer) -> dừng đọc nhãn ở Question
                break;
            }
            if pos + len > raw.len() {
                return None; // Gói tin bị cắt cụt / sai định dạng
            }

            let label = String::from_utf8_lossy(&raw[pos..pos + len]).to_string();
            labels.push(label);
            pos += len;
        }

        if labels.is_empty() || pos + 2 > raw.len() {
            return None;
        }

        // [MỚI] 2 byte ngay sau QNAME là QTYPE (loại bản ghi được hỏi)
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
            1 => "A",      // IPv4
            2 => "NS",     // Name Server
            5 => "CNAME",  // Alias
            15 => "MX",    // Mail Server
            16 => "TXT",   // Text record
            28 => "AAAA",  // IPv6
            65 => "HTTPS", // HTTPS Service Binding (trình duyệt hiện đại hay hỏi)
            _ => "OTHER",
        }
    }
}

// =========================================================================
// KHỐI 5 [CẬP NHẬT]: PHÂN TÍCH IPV4 + BẮT RIÊNG GÓI DNS PORT 53
// =========================================================================
fn inspect_ipv4(raw_ip: &[u8], count: u64) {
    let Some(ip) = Ipv4Packet::parse(raw_ip) else {
        return;
    };

    match ip.protocol {
        6 => {
            if let Some(tcp) = TcpSegment::parse(ip.payload) {
                // Chỉ in các gói mở/đóng kết nối TCP (SYN, FIN, RST) để log đỡ trôi khi theo dõi DNS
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
                // [MỚI] Nếu là lưu lượng DNS (cổng nguồn hoặc đích = 53) -> giải mã tên miền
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
// KHỐI 6: MAIN — MỞ CARD MẠNG & BẮT GÓI TIN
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
        println!("Vi du    : cargo run -- 4");
        return Ok(());
    };

    let idx: usize = idx_arg.parse()?;
    let device = devices
        .into_iter()
        .nth(idx)
        .ok_or("So thu tu card mang khong hop le!")?;

    println!(
        "[net-sentry] Dang giam sat DNS & TCP Handshake tren: {} ({})",
        device.name,
        device.desc.as_deref().unwrap_or("")
    );

    let mut cap = Capture::from_device(device)?
        .promisc(true)
        .snaplen(65535)
        .timeout(100)
        .open()?;

    let datalink = cap.get_datalink();
    println!(
        "[net-sentry] Linktype: {:?} | Nhan Ctrl+C de dung...\n",
        datalink
    );

    let mut packet_count: u64 = 0;

    loop {
        match cap.next_packet() {
            Ok(packet) => {
                packet_count += 1;
                if datalink == Linktype::ETHERNET {
                    if let Some(eth) = EthernetFrame::parse(packet.data) {
                        if eth.ethertype == 0x0800 {
                            inspect_ipv4(eth.payload, packet_count);
                        }
                    }
                } else if datalink == Linktype::NULL && packet.data.len() >= 4 {
                    let family = u32::from_ne_bytes(packet.data[0..4].try_into().unwrap());
                    if family == 2 {
                        inspect_ipv4(&packet.data[4..], packet_count);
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

// Test nhanh Bước 3 trên 2 cửa sổ PowerShell:
// Cửa sổ 1 (Chạy net-sentry trên card [4]):

// PowerShell

// cargo run -- 4

// Cửa sổ 2 (Thử phân giải vài tên miền):

// PowerShell

// nslookup github.com 8.8.8.8
// nslookup rust-lang.org 1.1.1.1

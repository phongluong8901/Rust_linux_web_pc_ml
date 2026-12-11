// Ta lên thẳng Bước 2: Bóc tách Zero-Copy IPv4 Header (IHL bitwise) + TCP/UDP Header & Cờ TCP (SYN, ACK, FIN, RST) rồi chạy test luôn trên card [4] cho tiện.

use pcap::{Capture, Device, Linktype};
use std::env;
use std::fmt;
use std::net::Ipv4Addr; // [MỚI] Kiểu địa chỉ IPv4 chuẩn của Rust (vd: 10.0.0.46)

// =========================================================================
// KHỐI 1: ETHERNET HEADER (TẦNG 2 - 14 BYTES)
// =========================================================================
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
// KHỐI 2 [MỚI]: IPV4 HEADER (TẦNG 3 - ĐỘ DÀI ĐỘNG 20..60 BYTES)
// =========================================================================
struct Ipv4Packet<'a> {
    ttl: u8,           // [MỚI] Time To Live: số bước nhảy router tối đa còn lại
    protocol: u8,      // [MỚI] Giao thức tầng 4 (1 = ICMP, 6 = TCP, 17 = UDP)
    src_ip: Ipv4Addr,  // [MỚI] Địa chỉ IPv4 nguồn (4 bytes)
    dst_ip: Ipv4Addr,  // [MỚI] Địa chỉ IPv4 đích (4 bytes)
    payload: &'a [u8], // [MỚI] Lát cắt zero-copy trỏ tới TCP/UDP Header bên trong
}

impl<'a> Ipv4Packet<'a> {
    fn parse(raw: &'a [u8]) -> Option<Self> {
        if raw.len() < 20 {
            // Header IPv4 tối thiểu là 20 byte
            return None;
        }
        let version = raw[0] >> 4; // [MỚI] Dịch phải 4 bit để lấy 4 bit cao (Version phải = 4)
        if version != 4 {
            return None;
        }
        // [MỚI] Lấy 4 bit thấp bằng `& 0x0F` ra IHL (đơn vị 32-bit word = 4 byte)
        let ihl = ((raw[0] & 0x0F) as usize) * 4;
        if ihl < 20 || ihl > raw.len() {
            // Kiểm tra IHL hợp lệ và không vượt kích thước gói
            return None;
        }

        // [MỚI] Đọc tổng độ dài gói IPv4 (tránh đọc lấn sang byte padding cuối khung Ethernet)
        let total_len = u16::from_be_bytes([raw[2], raw[3]]) as usize;
        let end = total_len.min(raw.len());
        if end < ihl {
            return None;
        }

        let ttl = raw[8]; // Byte 8: TTL
        let protocol = raw[9]; // Byte 9: Protocol (6 = TCP, 17 = UDP, 1 = ICMP)
        let src_ip = Ipv4Addr::new(raw[12], raw[13], raw[14], raw[15]); // Byte 12..15: IP nguồn
        let dst_ip = Ipv4Addr::new(raw[16], raw[17], raw[18], raw[19]); // Byte 16..19: IP đích

        Some(Ipv4Packet {
            ttl,
            protocol,
            src_ip,
            dst_ip,
            payload: &raw[ihl..end], // Cắt phần dữ liệu tầng 4 ngay sau độ dài động `ihl`
        })
    }
}

// =========================================================================
// KHỐI 3 [MỚI]: TCP & UDP HEADER (TẦNG 4)
// =========================================================================
struct TcpSegment<'a> {
    src_port: u16,     // [MỚI] Cổng nguồn (2 bytes Big-Endian)
    dst_port: u16,     // [MỚI] Cổng đích (2 bytes Big-Endian)
    flags: u8,         // [MỚI] 8 bit cờ điều khiển TCP (FIN, SYN, RST, PSH, ACK, URG)
    payload: &'a [u8], // [MỚI] Dữ liệu tầng ứng dụng (HTTP, TLS, ...)
}

impl<'a> TcpSegment<'a> {
    fn parse(raw: &'a [u8]) -> Option<Self> {
        if raw.len() < 20 {
            // Header TCP tối thiểu là 20 byte
            return None;
        }
        let src_port = u16::from_be_bytes([raw[0], raw[1]]);
        let dst_port = u16::from_be_bytes([raw[2], raw[3]]);
        // [MỚI] 4 bit cao của byte 12 là Data Offset (độ dài TCP header tính theo word 4 byte)
        let data_offset = ((raw[12] >> 4) as usize) * 4;
        if data_offset < 20 || data_offset > raw.len() {
            return None;
        }
        let flags = raw[13]; // [MỚI] Byte 13 chứa các bit cờ TCP

        Some(TcpSegment {
            src_port,
            dst_port,
            flags,
            payload: &raw[data_offset..],
        })
    }

    // [MỚI] Giải mã các bit cờ TCP thành chuỗi dễ đọc (vd: "SYN", "SYN,ACK", "FIN,ACK")
    fn flags_str(&self) -> String {
        let mut names = Vec::new();
        if self.flags & 0x02 != 0 {
            names.push("SYN");
        } // Bit 1 (0x02): Yêu cầu mở kết nối mới
        if self.flags & 0x10 != 0 {
            names.push("ACK");
        } // Bit 4 (0x10): Xác nhận đã nhận gói
        if self.flags & 0x01 != 0 {
            names.push("FIN");
        } // Bit 0 (0x01): Đóng kết nối bình thường
        if self.flags & 0x04 != 0 {
            names.push("RST");
        } // Bit 2 (0x04): Hủy/từ chối kết nối đột ngột
        if self.flags & 0x08 != 0 {
            names.push("PSH");
        } // Bit 3 (0x08): Đẩy dữ liệu ngay lên ứng dụng
        if names.is_empty() {
            "NONE".to_string()
        } else {
            names.join(",")
        }
    }
}

struct UdpDatagram<'a> {
    src_port: u16,     // [MỚI] Cổng UDP nguồn
    dst_port: u16,     // [MỚI] Cổng UDP đích
    payload: &'a [u8], // [MỚI] Dữ liệu tầng ứng dụng (DNS, QUIC, ...)
}

impl<'a> UdpDatagram<'a> {
    fn parse(raw: &'a [u8]) -> Option<Self> {
        if raw.len() < 8 {
            // Header UDP cố định đúng 8 byte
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
// KHỐI 4 [MỚI]: HÀM XỬ LÝ CHUNG CHO MỌI GÓI IPV4 (DÙNG ĐƯỢC CẢ ETHERNET & LOOPBACK)
// =========================================================================
fn inspect_ipv4(raw_ip: &[u8], count: u64) {
    let Some(ip) = Ipv4Packet::parse(raw_ip) else {
        return;
    };

    match ip.protocol {
        6 => {
            // Giao thức TCP
            if let Some(tcp) = TcpSegment::parse(ip.payload) {
                println!(
                    "#{:<6} | TCP  | {:>15}:{:<5} -> {:>15}:{:<5} | Flags: {:<11} | TTL: {:<3} | Data: {} B",
                    count,
                    ip.src_ip,
                    tcp.src_port,
                    ip.dst_ip,
                    tcp.dst_port,
                    tcp.flags_str(),
                    ip.ttl,
                    tcp.payload.len()
                );
            }
        }
        17 => {
            // Giao thức UDP
            if let Some(udp) = UdpDatagram::parse(ip.payload) {
                println!(
                    "#{:<6} | UDP  | {:>15}:{:<5} -> {:>15}:{:<5} |                    | TTL: {:<3} | Data: {} B",
                    count,
                    ip.src_ip,
                    udp.src_port,
                    ip.dst_ip,
                    udp.dst_port,
                    ip.ttl,
                    udp.payload.len()
                );
            }
        }
        1 => {
            // Giao thức ICMP (lệnh ping)
            println!(
                "#{:<6} | ICMP | {:>15}       -> {:>15}       | TTL: {:<3} | Data: {} B",
                count,
                ip.src_ip,
                ip.dst_ip,
                ip.ttl,
                ip.payload.len()
            );
        }
        _ => {} // Bỏ qua các giao thức IPv4 ít gặp khác để log gọn
    }
}

// =========================================================================
// KHỐI 5: MAIN — MỞ CARD MẠNG & BẮT GÓI TIN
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
        "[net-sentry] Dang giam sat: {} ({})",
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
                    // [MỚI] Bóc Ethernet -> chỉ xử lý tiếp nếu EtherType = 0x0800 (IPv4)
                    if let Some(eth) = EthernetFrame::parse(packet.data) {
                        if eth.ethertype == 0x0800 {
                            inspect_ipv4(eth.payload, packet_count);
                        }
                    }
                } else if datalink == Linktype::NULL && packet.data.len() >= 4 {
                    // [MỚI] Card Loopback: 4 byte đầu = 2 (AF_INET) là gói IPv4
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

// Chạy thử Bước 2 trên card mạng [4]:
// PowerShell

// cargo run -- 4
// Bạn sẽ thấy toàn bộ luồng TCP (kèm cờ SYN, SYN,ACK, PSH,ACK...), UDP, ICMP đi qua card 10.0.0.46 hiện lên sắc nét như Wireshark bản CLI

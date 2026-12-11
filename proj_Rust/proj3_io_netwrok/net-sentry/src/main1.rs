// Bước 1: Liệt kê Card mạng & Bóc tách Zero-Copy Ethernet Header (src/main.rs)

use pcap::{Capture, Device, Linktype}; // Capture: luồng bắt gói; Device: card mạng; Linktype: chuẩn khung tầng 2 (Ethernet/Loopback)
use std::env; // Đọc tham số CLI để chọn số thứ tự card mạng cần giám sát
use std::fmt; // Định dạng địa chỉ MAC 6 byte sang chuỗi xx:xx:xx:xx:xx:xx

// =========================================================================
// KHỐI 1: CẤU TRÚC ETHERNET HEADER (14 BYTES) & PARSER ZERO-COPY
// =========================================================================

// Bọc mảng 6 byte địa chỉ MAC để in ra dạng chuẩn "aa:bb:cc:dd:ee:ff"
struct MacAddr([u8; 6]);

impl fmt::Display for MacAddr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let b = &self.0; // Tham chiếu tới 6 byte địa chỉ vật lý
        write!(
            f,
            "{:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}",
            b[0],
            b[1],
            b[2],
            b[3],
            b[4],
            b[5] // In từng byte dưới dạng hệ 16 (hex) 2 chữ số
        )
    }
}

// Cấu trúc đại diện cho 1 khung Ethernet tầng 2 (không sao chép dữ liệu, mượn trực tiếp lát cắt `&'a [u8]`)
struct EthernetFrame<'a> {
    dst_mac: MacAddr,  // 6 byte đầu: Địa chỉ MAC đích
    src_mac: MacAddr,  // 6 byte tiếp: Địa chỉ MAC nguồn
    ethertype: u16, // 2 byte cuối: Mã giao thức tầng trên (0x0800 = IPv4, 0x0806 = ARP, 0x86DD = IPv6)
    payload: &'a [u8], // Lát cắt zero-copy trỏ thẳng tới phần dữ liệu bên trong khung Ethernet
}

impl<'a> EthernetFrame<'a> {
    // Bóc tách 14 byte đầu tiên của gói tin thô thành EthernetFrame
    fn parse(raw: &'a [u8]) -> Option<Self> {
        if raw.len() < 14 {
            // Khung Ethernet tối thiểu bắt buộc phải đủ 14 byte header
            return None; // Gói tin quá ngắn/lỗi -> bỏ qua
        }

        let mut dst = [0u8; 6]; // Mảng 6 byte chứa MAC đích
        dst.copy_from_slice(&raw[0..6]); // Sao chép byte 0..5

        let mut src = [0u8; 6]; // Mảng 6 byte chứa MAC nguồn
        src.copy_from_slice(&raw[6..12]); // Sao chép byte 6..11

        let ethertype = u16::from_be_bytes([raw[12], raw[13]]); // Ghép byte 12 và 13 theo chuẩn mạng Big-Endian

        Some(EthernetFrame {
            dst_mac: MacAddr(dst),
            src_mac: MacAddr(src),
            ethertype,
            payload: &raw[14..], // Phần payload bắt đầu ngay từ byte thứ 14 trở đi (zero-copy)
        })
    }

    // Chuyển mã số EtherType sang tên giao thức dễ đọc
    fn protocol_name(&self) -> &'static str {
        match self.ethertype {
            0x0800 => "IPv4", // Giao thức Internet v4
            0x0806 => "ARP",  // Giao thức phân giải địa chỉ MAC <-> IP
            0x86DD => "IPv6", // Giao thức Internet v6
            0x8100 => "VLAN", // Khung gắn thẻ mạng ảo 802.1Q
            _ => "OTHER",     // Các giao thức tầng 2 khác
        }
    }
}

// =========================================================================
// KHỐI 2: LIỆT KÊ CARD MẠNG & VÒNG LẶP BẮT GÓI TIN TRỰC TIẾP
// =========================================================================

// In danh sách tất cả card mạng Npcap tìm thấy trên máy kèm IP
fn print_devices(devices: &[Device]) {
    println!("Danh sach card mang kha dung tren may:");
    for (idx, dev) in devices.iter().enumerate() {
        let desc = dev.desc.as_deref().unwrap_or("Khong co mo ta"); // Tên hiển thị thân thiện của card mạng
        let ips: Vec<String> = dev
            .addresses
            .iter()
            .map(|a| a.addr.to_string()) // Lấy danh sách địa chỉ IPv4/IPv6 gắn trên card này
            .collect();
        println!("  [{}] {} | {} | IPs: {:?}", idx, dev.name, desc, ips);
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let devices = Device::list()?; // Truy vấn driver Npcap để lấy danh sách toàn bộ giao diện mạng
    if devices.is_empty() {
        eprintln!("Khong tim thay card mang nao! Hay kiem tra da cai dat Npcap chua.");
        return Ok(());
    }

    // Nếu người dùng không truyền số thứ tự card mạng -> in danh sách và hướng dẫn
    let Some(idx_arg) = env::args().nth(1) else {
        print_devices(&devices);
        println!("\nCach chay: cargo run -- <so_thu_tu_card_mang>");
        println!("Vi du    : cargo run -- 0");
        return Ok(());
    };

    let idx: usize = idx_arg.parse()?; // Đổi tham số CLI sang chỉ số mảng `usize`
    let device = devices
        .into_iter()
        .nth(idx)
        .ok_or("So thu tu card mang khong hop le!")?;

    println!(
        "[net-sentry] Dang mo card mang: {} ({})",
        device.name,
        device.desc.as_deref().unwrap_or("")
    );

    // Mở luồng bắt gói tin ở chế độ Promiscuous (bắt mọi gói đi qua card, không lọc bỏ gói ngoài MAC)
    let mut cap = Capture::from_device(device)?
        .promisc(true) // Bật chế độ bắt toàn bộ lưu lượng trên card mạng
        .snaplen(65535) // Độ dài tối đa chụp mỗi gói = 65535 bytes (không cắt cụt gói lớn)
        .timeout(100) // Thời gian chờ tối đa 100ms mỗi lần đọc để vòng lặp không treo cứng
        .open()?; // Kích hoạt phiên bắt gói tin

    let datalink = cap.get_datalink(); // Kiểm tra loại header tầng 2 của card mạng (Ethernet hay Loopback)
    println!(
        "[net-sentry] Linktype: {:?} | Nhan Ctrl+C de dung...\n",
        datalink
    );

    let mut packet_count: u64 = 0; // Bộ đếm tổng số gói tin đã bắt được

    loop {
        match cap.next_packet() {
            Ok(packet) => {
                packet_count += 1;
                if datalink == Linktype::ETHERNET {
                    // Card Wi-Fi / Ethernet thật: bóc tách 14 byte Ethernet Header
                    if let Some(eth) = EthernetFrame::parse(packet.data) {
                        println!(
                            "#{:<6} | {} -> {} | Type: {:<5} (0x{:04X}) | Payload: {} B",
                            packet_count,
                            eth.src_mac,
                            eth.dst_mac,
                            eth.protocol_name(),
                            eth.ethertype,
                            eth.payload.len()
                        );
                    }
                } else if datalink == Linktype::NULL && packet.data.len() >= 4 {
                    // Card Npcap Loopback (127.0.0.1): 4 byte đầu chứa mã họ giao thức (2 = IPv4)
                    let family = u32::from_ne_bytes(packet.data[0..4].try_into().unwrap());
                    println!(
                        "#{:<6} | [LOOPBACK] Family: {} | Payload: {} B",
                        packet_count,
                        family,
                        packet.data.len() - 4
                    );
                }
            }
            Err(pcap::Error::TimeoutExpired) => continue, // Hết 100ms chưa có gói mới -> quay lại chờ tiếp
            Err(e) => {
                eprintln!("[net-sentry] Loi doc goi tin: {}", e);
                break;
            }
        }
    }

    Ok(())
}

// Chạy thử Bước 1:
// Đặt biến môi trường trỏ tới thư mục Lib\x64 của Npcap SDK (nếu bạn giải nén ở đường dẫn khác thì thay đường dẫn tương ứng) rồi liệt kê card mạng:

// PowerShell

// $env:LIB = "C:\npcap-sdk\Lib\x64;$env:LIB"
// cargo run
// Xem danh sách card mạng in ra (chọn số thứ tự card Wi-Fi / Ethernet đang có IP mạng LAN, hoặc card NPF_Loopback), sau đó chạy:

// PowerShell

// cargo run -- 0
// Bạn sẽ thấy từng khung Ethernet chạy qua card mạng hiện lên theo thời gian thực với địa chỉ MAC nguồn/đích và IPv4 / ARP / IPv6

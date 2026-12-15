// Sang Bước 2 của net-sniffer: bổ sung bộ lọc gói tin từ dòng lệnh (--proto, --port, --ip) và Deep Packet Inspection (DPI) tầng ứng dụng để đọc trực tiếp:
// Tiêu đề HTTP (GET/POST/... kèm Host:)
// Tên miền truy vấn DNS (UDP cổng 53)
// Tên miền TLS SNI bên trong gói bắt tay TLS ClientHello (nhận diện trang web HTTPS đang mở mà không cần giải mã nội dung).

use std::env;
use std::error::Error;
use std::mem::{size_of, zeroed};
use std::net::{Ipv4Addr, UdpSocket};
use windows::Win32::Networking::WinSock::{
    bind, closesocket, recv, WSACleanup, WSAGetLastError, WSAIoctl, WSASocketW, WSAStartup,
    AF_INET, IN_ADDR, IN_ADDR_0, IPPROTO_IP, SEND_RECV_FLAGS, SOCKADDR, SOCKADDR_IN, SOCKET,
    SOCKET_ERROR, SOCK_RAW, WSADATA, WSA_FLAG_OVERLAPPED,
};

const SIO_RCVALL_CODE: u32 = 0x9800_0001;

// [M] Cấu hình bộ lọc gói tin đọc từ tham số dòng lệnh
struct PacketFilter {
    bind_ip: Option<Ipv4Addr>, // Chọn thủ công IP card mạng (nếu không truyền sẽ tự dò)
    proto: Option<u8>,         // Lọc theo giao thức: Some(6)=TCP, Some(17)=UDP, Some(1)=ICMP
    port: Option<u16>,         // Lọc theo cổng nguồn hoặc cổng đích (vd: 443, 80, 53)
    ip: Option<Ipv4Addr>,      // Lọc theo địa chỉ IP nguồn hoặc IP đích
}

impl PacketFilter {
    // [M] Phân tích các cờ dòng lệnh: --proto <tcp|udp|icmp> --port <u16> --ip <ipv4> --bind <ipv4>
    fn from_args() -> Result<Self, Box<dyn Error>> {
        let args: Vec<String> = env::args().skip(1).collect();
        let mut filter = Self {
            bind_ip: None,
            proto: None,
            port: None,
            ip: None,
        };

        let mut i = 0;
        while i < args.len() {
            match args[i].as_str() {
                "--proto" | "-p" => {
                    let val = args
                        .get(i + 1)
                        .ok_or("Thieu gia tri cho --proto (tcp|udp|icmp)")?;
                    filter.proto = Some(match val.to_ascii_lowercase().as_str() {
                        "tcp" => 6,
                        "udp" => 17,
                        "icmp" => 1,
                        _ => {
                            return Err(format!(
                                "Giao thuc khong ho tro: {val} (dung tcp|udp|icmp)"
                            )
                            .into())
                        }
                    });
                    i += 2;
                }
                "--port" => {
                    let val = args.get(i + 1).ok_or("Thieu gia tri cho --port")?;
                    filter.port = Some(val.parse()?);
                    i += 2;
                }
                "--ip" => {
                    let val = args.get(i + 1).ok_or("Thieu gia tri cho --ip")?;
                    filter.ip = Some(val.parse()?);
                    i += 2;
                }
                "--bind" => {
                    let val = args.get(i + 1).ok_or("Thieu gia tri cho --bind")?;
                    filter.bind_ip = Some(val.parse()?);
                    i += 2;
                }
                other => {
                    return Err(format!(
                        "Tham so khong hop le: '{other}'. Cach dung: cargo run -- [--proto tcp|udp|icmp] [--port 443] [--ip 1.1.1.1]"
                    )
                    .into());
                }
            }
        }

        Ok(filter)
    }

    // [M] Kiểm tra 1 gói tin có thỏa mãn toàn bộ điều kiện lọc hiện tại hay không
    fn matches(
        &self,
        proto: u8,
        src_ip: Ipv4Addr,
        dst_ip: Ipv4Addr,
        ports: Option<(u16, u16)>,
    ) -> bool {
        if let Some(p) = self.proto {
            if proto != p {
                return false;
            }
        }
        if let Some(target_ip) = self.ip {
            if src_ip != target_ip && dst_ip != target_ip {
                return false;
            }
        }
        if let Some(target_port) = self.port {
            match ports {
                Some((sp, dp)) if sp == target_port || dp == target_port => {}
                _ => return false,
            }
        }
        true
    }
}

struct RawSocketGuard {
    sock: SOCKET,
}

impl Drop for RawSocketGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = closesocket(self.sock);
            let _ = WSACleanup();
        }
    }
}

fn detect_local_ipv4() -> Result<Ipv4Addr, Box<dyn Error>> {
    let probe = UdpSocket::bind("0.0.0.0:0")?;
    probe.connect("8.8.8.8:80")?;
    match probe.local_addr()?.ip() {
        std::net::IpAddr::V4(ip) => Ok(ip),
        _ => Err("Khong tim thay dia chi IPv4 hop le".into()),
    }
}

fn open_sniffer_socket(local_ip: Ipv4Addr) -> Result<RawSocketGuard, Box<dyn Error>> {
    unsafe {
        let mut wsa_data: WSADATA = zeroed();
        let init_res = WSAStartup(0x0202, &mut wsa_data);
        if init_res != 0 {
            return Err(format!("WSAStartup that bai (ma loi: {init_res})").into());
        }

        let sock = match WSASocketW(
            AF_INET.0 as i32,
            SOCK_RAW.0,
            IPPROTO_IP.0,
            None,
            0,
            WSA_FLAG_OVERLAPPED,
        ) {
            Ok(s) => s,
            Err(e) => {
                let _ = WSACleanup();
                return Err(format!(
                    "WSASocketW that bai ({e}). Hay chay PowerShell voi quyen Administrator!"
                )
                .into());
            }
        };

        let addr = SOCKADDR_IN {
            sin_family: AF_INET,
            sin_port: 0,
            sin_addr: IN_ADDR {
                S_un: IN_ADDR_0 {
                    S_addr: u32::from_ne_bytes(local_ip.octets()),
                },
            },
            sin_zero: [0; 8],
        };

        if bind(
            sock,
            &addr as *const SOCKADDR_IN as *const SOCKADDR,
            size_of::<SOCKADDR_IN>() as i32,
        ) == SOCKET_ERROR
        {
            let err = WSAGetLastError().0;
            let _ = closesocket(sock);
            let _ = WSACleanup();
            return Err(format!("bind({local_ip}) that bai (WinSock error {err})").into());
        }

        let rcvall_mode: u32 = 1;
        let mut bytes_returned: u32 = 0;
        let ioctl_res = WSAIoctl(
            sock,
            SIO_RCVALL_CODE,
            Some(&rcvall_mode as *const u32 as *const _),
            size_of::<u32>() as u32,
            None,
            0,
            &mut bytes_returned,
            None,
            None,
        );
        if ioctl_res == SOCKET_ERROR {
            let err = WSAGetLastError().0;
            let _ = closesocket(sock);
            let _ = WSACleanup();
            return Err(format!("WSAIoctl(SIO_RCVALL) that bai (WinSock error {err})").into());
        }

        Ok(RawSocketGuard { sock })
    }
}

fn format_tcp_flags(flags: u8) -> String {
    let mut list = Vec::new();
    if (flags & 0x02) != 0 {
        list.push("SYN");
    }
    if (flags & 0x10) != 0 {
        list.push("ACK");
    }
    if (flags & 0x08) != 0 {
        list.push("PSH");
    }
    if (flags & 0x01) != 0 {
        list.push("FIN");
    }
    if (flags & 0x04) != 0 {
        list.push("RST");
    }
    if list.is_empty() {
        format!("0x{flags:02x}")
    } else {
        format!("[{}]", list.join(","))
    }
}

// [M] DPI HTTP: phát hiện dòng yêu cầu HTTP (GET/POST/...) và trích xuất header Host:
fn extract_http_info(data: &[u8]) -> Option<String> {
    let prefixes: [&[u8]; 6] = [b"GET ", b"POST ", b"PUT ", b"DELETE ", b"HEAD ", b"HTTP/1."];
    if !prefixes.iter().any(|p| data.starts_with(p)) {
        return None;
    }
    let text = std::str::from_utf8(data).ok()?;
    let mut lines = text.lines();
    let first_line = lines.next()?.trim();
    let host = lines
        .find(|l| l.len() > 5 && l[..5].eq_ignore_ascii_case("host:"))
        .map(|l| l[5..].trim());

    match host {
        Some(h) => Some(format!("HTTP: {first_line} | Host: {h}")),
        None => Some(format!("HTTP: {first_line}")),
    }
}

// [M] DPI TLS: giải mã gói bắt tay TLS ClientHello để trích xuất tên miền SNI (HTTPS)
fn extract_tls_sni(data: &[u8]) -> Option<String> {
    // TLS Record Header: byte 0 = 0x16 (Handshake), byte 1 = 0x03 (TLS 1.x), byte 5 = 0x01 (ClientHello)
    if data.len() < 44 || data[0] != 0x16 || data[1] != 0x03 || data[5] != 0x01 {
        return None;
    }

    let mut pos = 43; // Bỏ qua Record Header (5B) + Handshake Header (4B) + Version (2B) + Random (32B)
    let session_id_len = *data.get(pos)? as usize;
    pos += 1 + session_id_len; // Nhảy qua Session ID

    let cipher_len = u16::from_be_bytes([*data.get(pos)?, *data.get(pos + 1)?]) as usize;
    pos += 2 + cipher_len; // Nhảy qua danh sách Cipher Suites

    let comp_len = *data.get(pos)? as usize;
    pos += 1 + comp_len; // Nhảy qua danh sách Compression Methods

    let ext_total_len = u16::from_be_bytes([*data.get(pos)?, *data.get(pos + 1)?]) as usize;
    pos += 2;
    let ext_end = (pos + ext_total_len).min(data.len());

    // Duyệt qua từng TLS Extension để tìm loại 0x0000 (Server Name Indication - SNI)
    while pos + 4 <= ext_end {
        let ext_type = u16::from_be_bytes([data[pos], data[pos + 1]]);
        let ext_len = u16::from_be_bytes([data[pos + 2], data[pos + 3]]) as usize;
        pos += 4;
        if pos + ext_len > ext_end {
            break;
        }
        if ext_type == 0x0000 && ext_len >= 5 {
            // Cấu trúc SNI: 2 byte list_len + 1 byte name_type (0=host_name) + 2 byte name_len + chuỗi tên miền
            let name_type = data[pos + 2];
            let name_len = u16::from_be_bytes([data[pos + 3], data[pos + 4]]) as usize;
            if name_type == 0 && pos + 5 + name_len <= ext_end {
                let sni = std::str::from_utf8(&data[pos + 5..pos + 5 + name_len]).ok()?;
                return Some(format!("TLS SNI: {sni}"));
            }
        }
        pos += ext_len;
    }

    None
}

// [M] DPI DNS: trích xuất tên miền đang được truy vấn/phản hồi từ gói UDP cổng 53
fn extract_dns_domain(data: &[u8]) -> Option<String> {
    if data.len() < 14 {
        return None;
    }
    let is_response = (data[2] & 0x80) != 0;
    let mut idx = 12;
    let mut labels = Vec::new();

    loop {
        let &len = data.get(idx)?;
        if len == 0 {
            break;
        }
        if (len & 0xC0) != 0 {
            return None;
        }
        idx += 1;
        let end = idx + (len as usize);
        if end > data.len() {
            return None;
        }
        labels.push(String::from_utf8_lossy(&data[idx..end]).into_owned());
        idx = end;
    }

    if labels.is_empty() {
        return None;
    }
    let kind = if is_response { "Resp" } else { "Query" };
    Some(format!("DNS {kind}: {}", labels.join(".")))
}

// [M] Thêm tham số `filter` và trả về `true` nếu gói tin khớp bộ lọc để đếm chính xác
fn inspect_ipv4_packet(pkt: &[u8], packet_num: u64, filter: &PacketFilter) -> bool {
    if pkt.len() < 20 {
        return false;
    }

    let version = pkt[0] >> 4;
    if version != 4 {
        return false;
    }

    let ihl = ((pkt[0] & 0x0F) as usize) * 4;
    if pkt.len() < ihl {
        return false;
    }

    let total_len = u16::from_be_bytes([pkt[2], pkt[3]]) as usize;
    let ttl = pkt[8];
    let proto = pkt[9];
    let src_ip = Ipv4Addr::new(pkt[12], pkt[13], pkt[14], pkt[15]);
    let dst_ip = Ipv4Addr::new(pkt[16], pkt[17], pkt[18], pkt[19]);
    let payload = &pkt[ihl..];

    match proto {
        6 => {
            if payload.len() < 20 {
                return false;
            }
            let src_port = u16::from_be_bytes([payload[0], payload[1]]);
            let dst_port = u16::from_be_bytes([payload[2], payload[3]]);
            if !filter.matches(proto, src_ip, dst_ip, Some((src_port, dst_port))) {
                // [M]
                return false;
            }

            let tcp_hdr_len = ((payload[12] >> 4) as usize) * 4;
            let flags = payload[13];
            let app_data = payload.get(tcp_hdr_len..).unwrap_or(&[]); // [M] Tách phần payload tầng ứng dụng

            // [M] Thử giải mã HTTP hoặc TLS SNI nếu gói TCP có mang dữ liệu ứng dụng
            let dpi_info = extract_http_info(app_data)
                .or_else(|| extract_tls_sni(app_data))
                .map(|s| format!(" | {s}"))
                .unwrap_or_default();

            println!(
                "#{:<6} | TCP  | {:>15}:{:<5} -> {:>15}:{:<5} | TTL:{:<3} | Len:{:<4} | {}{}",
                packet_num,
                src_ip,
                src_port,
                dst_ip,
                dst_port,
                ttl,
                total_len,
                format_tcp_flags(flags),
                dpi_info // [M]
            );
            true
        }
        17 => {
            if payload.len() < 8 {
                return false;
            }
            let src_port = u16::from_be_bytes([payload[0], payload[1]]);
            let dst_port = u16::from_be_bytes([payload[2], payload[3]]);
            if !filter.matches(proto, src_ip, dst_ip, Some((src_port, dst_port))) {
                // [M]
                return false;
            }

            let udp_data = &payload[8..]; // [M] Payload sau 8 byte UDP Header
            let dpi_info = if src_port == 53 || dst_port == 53 {
                extract_dns_domain(udp_data)
                    .map(|s| format!(" | {s}"))
                    .unwrap_or_default()
            } else {
                String::new()
            };

            println!(
                "#{:<6} | UDP  | {:>15}:{:<5} -> {:>15}:{:<5} | TTL:{:<3} | Len:{:<4} | Data:{:<4}{}",
                packet_num,
                src_ip,
                src_port,
                dst_ip,
                dst_port,
                ttl,
                total_len,
                udp_data.len(),
                dpi_info // [M]
            );
            true
        }
        1 => {
            if payload.len() < 4 || !filter.matches(proto, src_ip, dst_ip, None) {
                // [M]
                return false;
            }
            let icmp_type = payload[0];
            let icmp_code = payload[1];
            let desc = match (icmp_type, icmp_code) {
                (8, 0) => "Echo Request (Ping)",
                (0, 0) => "Echo Reply (Pong)",
                (3, _) => "Destination Unreachable",
                (11, _) => "Time Exceeded",
                _ => "ICMP Other",
            };

            println!(
                "#{:<6} | ICMP | {:>21} -> {:>21} | TTL:{:<3} | Len:{:<4} | Type:{}/{} ({})",
                packet_num, src_ip, dst_ip, ttl, total_len, icmp_type, icmp_code, desc
            );
            true
        }
        other => {
            if !filter.matches(other, src_ip, dst_ip, None) {
                // [M]
                return false;
            }
            println!(
                "#{:<6} | P:{:<2} | {:>21} -> {:>21} | TTL:{:<3} | Len:{:<4}",
                packet_num, other, src_ip, dst_ip, ttl, total_len
            );
            true
        }
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    let filter = PacketFilter::from_args()?; // [M] Đọc các tùy chọn lọc từ dòng lệnh
    let local_ip = match filter.bind_ip {
        Some(ip) => ip,
        None => detect_local_ipv4()?,
    };

    let guard = open_sniffer_socket(local_ip)?;
    println!("[NET-SNIFFER] Dang bat goi tin IPv4 tren card mang: {local_ip}");
    println!(
        "[NET-SNIFFER] Bo loc -> proto: {:?} | port: {:?} | ip: {:?}", // [M]
        filter.proto, filter.port, filter.ip
    );
    println!("[NET-SNIFFER] Nhan Ctrl+C de dung.\n");

    let mut buf = vec![0_u8; 65535];
    let mut matched_num = 0_u64;

    loop {
        let received = unsafe { recv(guard.sock, &mut buf, SEND_RECV_FLAGS(0)) };
        if received <= 0 {
            continue;
        }
        if inspect_ipv4_packet(&buf[..received as usize], matched_num + 1, &filter) {
            matched_num += 1;
        }
    }
}

// 2. Chạy và kiểm tra
// Mở PowerShell quyền Administrator tại thư mục net-sniffer và thử lần lượt các bộ lọc:
// # 1. Chỉ bắt gói HTTPS (cổng 443) để xem tên miền TLS SNI khi bạn mở web
// Start-Process powershell -Verb RunAs -ArgumentList "-NoExit", "-Command", "Set-Location '$PWD'; cargo run -- --proto tcp --port 443"

// # 2. Chỉ bắt gói DNS (UDP cổng 53) để xem tên miền máy tính đang phân giải
// Start-Process powershell -Verb RunAs -ArgumentList "-NoExit", "-Command", "Set-Location '$PWD'; cargo run -- --proto udp --port 53"
// Khi mở một trang web bất kỳ (ví dụ [https://github.com](https://github.com) hoặc [https://rust-lang.org](https://rust-lang.org)), cửa sổ lọc cổng 443 sẽ hiện dòng | TLS SNI: github.com, còn cửa sổ lọc cổng 53 sẽ hiện | DNS Query: github.com.

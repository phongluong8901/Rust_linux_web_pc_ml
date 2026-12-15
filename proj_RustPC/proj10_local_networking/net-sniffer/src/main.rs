// Sang Bước 3 (bước cuối của net-sniffer): tích hợp bảng thống kê lưu lượng trực tiếp (tự động in định kỳ mỗi 5 giây gồm tổng dung lượng KB/MB, tỷ lệ TCP/UDP/ICMP, Top 5 IP giao tiếp nhiều nhất) và xuất lưu vết gói tin ra file capture.jsonl qua cờ --out.

use std::collections::HashMap; // [M] Đếm lưu lượng (gói/byte) theo từng địa chỉ IP để tìm Top IP
use std::env;
use std::error::Error;
use std::fs::{File, OpenOptions}; // [M] Mở/tạo file capture.jsonl lưu vết gói tin
use std::io::{BufWriter, Write}; // [M] Ghi đệm hiệu năng cao xuống ổ đĩa, tránh nghẽn luồng bắt gói
use std::mem::{size_of, zeroed};
use std::net::{Ipv4Addr, UdpSocket};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH}; // [M] Đo chu kỳ 5s in thống kê và gắn timestamp cho JSONL
use windows::Win32::Networking::WinSock::{
    bind, closesocket, recv, WSACleanup, WSAGetLastError, WSAIoctl, WSASocketW, WSAStartup,
    AF_INET, IN_ADDR, IN_ADDR_0, IPPROTO_IP, SEND_RECV_FLAGS, SOCKADDR, SOCKADDR_IN, SOCKET,
    SOCKET_ERROR, SOCK_RAW, WSADATA, WSA_FLAG_OVERLAPPED,
};

const SIO_RCVALL_CODE: u32 = 0x9800_0001;
const STATS_INTERVAL_SECS: u64 = 5; // [M] Chu kỳ tự động in bảng thống kê lưu lượng (giây)

struct PacketFilter {
    bind_ip: Option<Ipv4Addr>,
    proto: Option<u8>,
    port: Option<u16>,
    ip: Option<Ipv4Addr>,
    out_file: Option<String>, // [M] Đường dẫn file .jsonl xuất lưu vết gói tin (vd: --out capture.jsonl)
}

impl PacketFilter {
    fn from_args() -> Result<Self, Box<dyn Error>> {
        let args: Vec<String> = env::args().skip(1).collect();
        let mut filter = Self {
            bind_ip: None,
            proto: None,
            port: None,
            ip: None,
            out_file: None, // [M]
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
                "--out" | "-o" => {
                    // [M] Chỉ định file xuất dữ liệu JSONL
                    let val = args.get(i + 1).ok_or("Thieu ten file cho --out")?;
                    filter.out_file = Some(val.clone());
                    i += 2;
                }
                other => {
                    return Err(format!(
                        "Tham so khong hop le: '{other}'. Cach dung: cargo run -- [--proto tcp|udp|icmp] [--port 443] [--ip 1.1.1.1] [--out capture.jsonl]"
                    )
                    .into());
                }
            }
        }

        Ok(filter)
    }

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

// [M] Bộ thống kê lưu lượng mạng tích lũy theo thời gian thực
struct TrafficStats {
    started_at: Instant,
    local_ip: Ipv4Addr,
    total_packets: u64,
    total_bytes: u64,
    tcp_packets: u64,
    udp_packets: u64,
    icmp_packets: u64,
    other_packets: u64,
    per_ip: HashMap<Ipv4Addr, (u64, u64)>, // IP -> (số gói, tổng byte)
}

impl TrafficStats {
    fn new(local_ip: Ipv4Addr) -> Self {
        Self {
            started_at: Instant::now(),
            local_ip,
            total_packets: 0,
            total_bytes: 0,
            tcp_packets: 0,
            udp_packets: 0,
            icmp_packets: 0,
            other_packets: 0,
            per_ip: HashMap::new(),
        }
    }

    // [M] Ghi nhận 1 gói tin khớp bộ lọc vào bộ đếm
    fn record(&mut self, proto: u8, src_ip: Ipv4Addr, dst_ip: Ipv4Addr, len: usize) {
        let bytes = len as u64;
        self.total_packets += 1;
        self.total_bytes += bytes;

        match proto {
            6 => self.tcp_packets += 1,
            17 => self.udp_packets += 1,
            1 => self.icmp_packets += 1,
            _ => self.other_packets += 1,
        }

        // Ưu tiên thống kê IP đối tác (remote IP) khác với IP card mạng cục bộ
        let remote_ip = if src_ip == self.local_ip {
            dst_ip
        } else {
            src_ip
        };
        let entry = self.per_ip.entry(remote_ip).or_insert((0, 0));
        entry.0 += 1;
        entry.1 += bytes;
    }

    // [M] In bảng tóm tắt lưu lượng và Top 5 IP giao tiếp nhiều nhất
    fn print_summary(&self) {
        let elapsed = self.started_at.elapsed().as_secs_f64().max(0.001);
        let pps = self.total_packets as f64 / elapsed;
        let kb = self.total_bytes as f64 / 1024.0;
        let total = self.total_packets.max(1) as f64;

        let tcp_pct = (self.tcp_packets as f64 / total) * 100.0;
        let udp_pct = (self.udp_packets as f64 / total) * 100.0;
        let icmp_pct = (self.icmp_packets as f64 / total) * 100.0;

        let mut top_ips: Vec<(Ipv4Addr, u64, u64)> = self
            .per_ip
            .iter()
            .map(|(&ip, &(pkts, bytes))| (ip, pkts, bytes))
            .collect();
        top_ips.sort_by(|a, b| b.2.cmp(&a.2)); // Sắp xếp giảm dần theo tổng dung lượng byte

        println!(
            "\n==================== [STATS {:.1}s] ====================",
            elapsed
        );
        println!(
            "Tong: {} goi ({:.1} pkt/s) | Dung luong: {:.2} KB ({:.2} MB)",
            self.total_packets,
            pps,
            kb,
            kb / 1024.0
        );
        println!(
            "Giao thuc -> TCP: {} ({:.1}%) | UDP: {} ({:.1}%) | ICMP: {} ({:.1}%) | Other: {}",
            self.tcp_packets,
            tcp_pct,
            self.udp_packets,
            udp_pct,
            self.icmp_packets,
            icmp_pct,
            self.other_packets
        );
        println!("Top 5 IP giao tiep nhieu nhat:");
        for (idx, (ip, pkts, bytes)) in top_ips.into_iter().take(5).enumerate() {
            println!(
                "  {}. {:<15} -> {:>6} goi | {:>8.2} KB",
                idx + 1,
                ip,
                pkts,
                bytes as f64 / 1024.0
            );
        }
        println!("======================================================\n");
    }
}

// [M] Escape ký tự đặc biệt để xuất chuỗi JSON hợp lệ không cần thêm crate serde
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

// [M] Ghi 1 dòng JSONL mô tả gói tin vào file capture.jsonl
fn write_jsonl_record(
    writer: &mut BufWriter<File>,
    packet_num: u64,
    proto: &str,
    src_ip: Ipv4Addr,
    src_port: Option<u16>,
    dst_ip: Ipv4Addr,
    dst_port: Option<u16>,
    ttl: u8,
    total_len: usize,
    info: &str,
) {
    let ts_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let sp = src_port.map_or_else(|| "null".to_string(), |p| p.to_string());
    let dp = dst_port.map_or_else(|| "null".to_string(), |p| p.to_string());
    let clean_info = escape_json(info);

    let _ = writeln!(
        writer,
        "{{\"ts_ms\":{ts_ms},\"id\":{packet_num},\"proto\":\"{proto}\",\"src_ip\":\"{src_ip}\",\"src_port\":{sp},\"dst_ip\":\"{dst_ip}\",\"dst_port\":{dp},\"ttl\":{ttl},\"len\":{total_len},\"info\":\"{clean_info}\"}}"
    );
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

fn extract_tls_sni(data: &[u8]) -> Option<String> {
    if data.len() < 44 || data[0] != 0x16 || data[1] != 0x03 || data[5] != 0x01 {
        return None;
    }

    let mut pos = 43;
    let session_id_len = *data.get(pos)? as usize;
    pos += 1 + session_id_len;

    let cipher_len = u16::from_be_bytes([*data.get(pos)?, *data.get(pos + 1)?]) as usize;
    pos += 2 + cipher_len;

    let comp_len = *data.get(pos)? as usize;
    pos += 1 + comp_len;

    let ext_total_len = u16::from_be_bytes([*data.get(pos)?, *data.get(pos + 1)?]) as usize;
    pos += 2;
    let ext_end = (pos + ext_total_len).min(data.len());

    while pos + 4 <= ext_end {
        let ext_type = u16::from_be_bytes([data[pos], data[pos + 1]]);
        let ext_len = u16::from_be_bytes([data[pos + 2], data[pos + 3]]) as usize;
        pos += 4;
        if pos + ext_len > ext_end {
            break;
        }
        if ext_type == 0x0000 && ext_len >= 5 {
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

fn inspect_ipv4_packet(
    pkt: &[u8],
    packet_num: u64,
    filter: &PacketFilter,
    stats: &mut TrafficStats,            // [M] Cập nhật thống kê lưu lượng
    jsonl: &mut Option<BufWriter<File>>, // [M] Ghi lưu vết ra file JSONL nếu bật --out
) -> bool {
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
                return false;
            }

            let tcp_hdr_len = ((payload[12] >> 4) as usize) * 4;
            let flags = payload[13];
            let flags_str = format_tcp_flags(flags);
            let app_data = payload.get(tcp_hdr_len..).unwrap_or(&[]);

            let dpi_raw = extract_http_info(app_data).or_else(|| extract_tls_sni(app_data));
            let dpi_display = dpi_raw
                .as_deref()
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
                flags_str,
                dpi_display
            );

            stats.record(proto, src_ip, dst_ip, total_len); // [M]
            if let Some(w) = jsonl.as_mut() {
                // [M]
                let info = match dpi_raw {
                    Some(d) => format!("{flags_str} {d}"),
                    None => flags_str,
                };
                write_jsonl_record(
                    w,
                    packet_num,
                    "TCP",
                    src_ip,
                    Some(src_port),
                    dst_ip,
                    Some(dst_port),
                    ttl,
                    total_len,
                    &info,
                );
            }
            true
        }
        17 => {
            if payload.len() < 8 {
                return false;
            }
            let src_port = u16::from_be_bytes([payload[0], payload[1]]);
            let dst_port = u16::from_be_bytes([payload[2], payload[3]]);
            if !filter.matches(proto, src_ip, dst_ip, Some((src_port, dst_port))) {
                return false;
            }

            let udp_data = &payload[8..];
            let dpi_raw = if src_port == 53 || dst_port == 53 {
                extract_dns_domain(udp_data)
            } else {
                None
            };
            let dpi_display = dpi_raw
                .as_deref()
                .map(|s| format!(" | {s}"))
                .unwrap_or_default();

            println!(
                "#{:<6} | UDP  | {:>15}:{:<5} -> {:>15}:{:<5} | TTL:{:<3} | Len:{:<4} | Data:{:<4}{}",
                packet_num, src_ip, src_port, dst_ip, dst_port, ttl, total_len, udp_data.len(), dpi_display
            );

            stats.record(proto, src_ip, dst_ip, total_len); // [M]
            if let Some(w) = jsonl.as_mut() {
                // [M]
                write_jsonl_record(
                    w,
                    packet_num,
                    "UDP",
                    src_ip,
                    Some(src_port),
                    dst_ip,
                    Some(dst_port),
                    ttl,
                    total_len,
                    dpi_raw.as_deref().unwrap_or(""),
                );
            }
            true
        }
        1 => {
            if payload.len() < 4 || !filter.matches(proto, src_ip, dst_ip, None) {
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

            stats.record(proto, src_ip, dst_ip, total_len); // [M]
            if let Some(w) = jsonl.as_mut() {
                // [M]
                let info = format!("Type:{icmp_type}/{icmp_code} ({desc})");
                write_jsonl_record(
                    w, packet_num, "ICMP", src_ip, None, dst_ip, None, ttl, total_len, &info,
                );
            }
            true
        }
        other => {
            if !filter.matches(other, src_ip, dst_ip, None) {
                return false;
            }
            println!(
                "#{:<6} | P:{:<2} | {:>21} -> {:>21} | TTL:{:<3} | Len:{:<4}",
                packet_num, other, src_ip, dst_ip, ttl, total_len
            );

            stats.record(other, src_ip, dst_ip, total_len); // [M]
            if let Some(w) = jsonl.as_mut() {
                // [M]
                write_jsonl_record(
                    w,
                    packet_num,
                    &format!("P{other}"),
                    src_ip,
                    None,
                    dst_ip,
                    None,
                    ttl,
                    total_len,
                    "",
                );
            }
            true
        }
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    let filter = PacketFilter::from_args()?;
    let local_ip = match filter.bind_ip {
        Some(ip) => ip,
        None => detect_local_ipv4()?,
    };

    // [M] Mở file JSONL nếu người dùng truyền cờ --out
    let mut jsonl_writer = match &filter.out_file {
        Some(path) => {
            let file = OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(true)
                .open(path)?;
            println!("[NET-SNIFFER] Dang ghi luu vet goi tin -> {path}");
            Some(BufWriter::new(file))
        }
        None => None,
    };

    let guard = open_sniffer_socket(local_ip)?;
    println!("[NET-SNIFFER] Dang bat goi tin IPv4 tren card mang: {local_ip}");
    println!(
        "[NET-SNIFFER] Bo loc -> proto: {:?} | port: {:?} | ip: {:?}",
        filter.proto, filter.port, filter.ip
    );
    println!(
        "[NET-SNIFFER] Tu dong in thong ke moi {STATS_INTERVAL_SECS}s. Nhan Ctrl+C de dung.\n"
    );

    let mut stats = TrafficStats::new(local_ip); // [M]
    let mut last_summary = Instant::now(); // [M]
    let mut buf = vec![0_u8; 65535];
    let mut matched_num = 0_u64;

    loop {
        let received = unsafe { recv(guard.sock, &mut buf, SEND_RECV_FLAGS(0)) };
        if received <= 0 {
            continue;
        }
        if inspect_ipv4_packet(
            &buf[..received as usize],
            matched_num + 1,
            &filter,
            &mut stats,
            &mut jsonl_writer,
        ) {
            matched_num += 1;
        }

        // [M] Cứ mỗi 5 giây in bảng thống kê và flush bộ đệm JSONL xuống đĩa
        if last_summary.elapsed() >= Duration::from_secs(STATS_INTERVAL_SECS) {
            stats.print_summary();
            if let Some(w) = jsonl_writer.as_mut() {
                let _ = w.flush();
            }
            last_summary = Instant::now();
        }
    }
}

// 2. Chạy và kiểm tra
// # 1. Chạy net-sniffer dưới quyền Administrator và xuất lưu vết ra capture.jsonl
// Start-Process powershell -Verb RunAs -ArgumentList "-NoExit", "-Command", "Set-Location '$PWD'; cargo run -- --out capture.jsonl"
// Đợi 5–10 giây trong lúc mở vài trang web hoặc ping 1.1.1.1: cửa sổ Admin sẽ tự động in bảng ==================== [STATS 5.0s] ==================== kèm Top 5 IP.
// Xem nội dung file lưu vết sau khi dừng (Ctrl+C):
// Get-Content capture.jsonl | Select-Object -First 10

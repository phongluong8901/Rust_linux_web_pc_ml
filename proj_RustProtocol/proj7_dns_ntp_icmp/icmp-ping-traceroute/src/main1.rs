use socket2::{Domain, Protocol, SockAddr, Socket, Type}; // Raw Socket cấp thấp
use std::env; // Đọc tham số dòng lệnh (host đích, số gói ping)
use std::error::Error; // Kiểu lỗi tổng quát Box<dyn Error>
use std::mem::MaybeUninit; // Bộ đệm chưa khởi tạo mà socket2::recv_from yêu cầu
use std::net::{IpAddr, Ipv4Addr, SocketAddr, ToSocketAddrs}; // Phân giải tên miền -> IPv4
use std::time::{Duration, Instant}; // Đo RTT và đặt timeout đọc socket

// Các mã ICMP Type chuẩn (RFC 792)
const ICMP_ECHO_REPLY: u8 = 0; // Phản hồi Ping thành công
const ICMP_ECHO_REQUEST: u8 = 8; // Gói yêu cầu Ping

// Tính Internet Checksum 16-bit (One's Complement Sum) chuẩn RFC 1071
fn icmp_checksum(data: &[u8]) -> u16 {
    let mut sum: u32 = 0;
    let mut chunks = data.chunks_exact(2);

    // Cộng từng cặp 2 byte (Big-Endian) vào bộ tích lũy 32-bit
    for chunk in &mut chunks {
        sum += u16::from_be_bytes([chunk[0], chunk[1]]) as u32;
    }
    // Nếu tổng số byte là lẻ, đệm thêm 0x00 vào byte cuối
    if let Some(&rem) = chunks.remainder().first() {
        sum += (rem as u32) << 8;
    }

    // Gấp các bit tràn (carry) ở 16-bit cao cộng ngược vào 16-bit thấp
    while (sum >> 16) != 0 {
        sum = (sum & 0xFFFF) + (sum >> 16);
    }

    // Đảo bit toàn bộ (One's Complement)
    !(sum as u16)
}

// Dựng 1 gói ICMP Echo Request: [Type(1)][Code(1)][Checksum(2)][Id(2)][Seq(2)][Payload]
fn build_echo_request(id: u16, seq: u16, payload: &[u8]) -> Vec<u8> {
    let mut packet = Vec::with_capacity(8 + payload.len());
    packet.push(ICMP_ECHO_REQUEST); // Byte 0: Type = 8 (Echo Request)
    packet.push(0); // Byte 1: Code = 0
    packet.extend_from_slice(&[0, 0]); // Byte 2..3: Tạm để Checksum = 0 khi tính toán
    packet.extend_from_slice(&id.to_be_bytes()); // Byte 4..5: Identifier (khớp tiến trình)
    packet.extend_from_slice(&seq.to_be_bytes()); // Byte 6..7: Sequence Number (tăng dần 1, 2, 3...)
    packet.extend_from_slice(payload);

    // Tính checksum trên toàn bộ gói rồi ghi ngược vào byte 2..3
    let csum = icmp_checksum(&packet);
    let csum_bytes = csum.to_be_bytes();
    packet[2] = csum_bytes[0];
    packet[3] = csum_bytes[1];
    packet
}

// Phân giải tên miền hoặc chuỗi IP sang địa chỉ IPv4
fn resolve_ipv4(target: &str) -> Result<Ipv4Addr, Box<dyn Error>> {
    if let Ok(ip) = target.parse::<Ipv4Addr>() {
        return Ok(ip);
    }
    let addrs = (target, 0).to_socket_addrs()?;
    for addr in addrs {
        if let IpAddr::V4(v4) = addr.ip() {
            return Ok(v4);
        }
    }
    Err(format!("Khong tim thay dia chi IPv4 cho '{target}'").into())
}

// Chạy công cụ Ping chuẩn ICMP
fn run_ping(target: &str, count: u16) -> Result<(), Box<dyn Error>> {
    let dest_ip = resolve_ipv4(target)?;
    let dest_addr = SockAddr::from(SocketAddr::new(IpAddr::V4(dest_ip), 0));

    // Mở Raw Socket giao thức ICMPv4 (yêu cầu quyền Administrator trên Windows hoặc sudo trên Linux)
    let socket = Socket::new(Domain::IPV4, Type::RAW, Some(Protocol::ICMPV4)).map_err(|e| {
        format!("Khong the mo Raw Socket ({e}). Hay chay PowerShell voi quyen Administrator (hoac sudo tren Linux)!")
    })?;
    socket.set_read_timeout(Some(Duration::from_secs(2)))?;

    // Dùng 16-bit thấp của Process ID làm ICMP Identifier để phân biệt với các tiến trình ping khác
    let pid = (std::process::id() & 0xFFFF) as u16;
    let payload = b"rust-icmp-ping-payload-2026";

    println!(
        "PING {target} ({dest_ip}) voi {} byte du lieu:\n",
        payload.len()
    );

    let mut received = 0_u16;
    let mut rtts_ms = Vec::new();

    for seq in 1..=count {
        let req = build_echo_request(pid, seq, payload);
        let send_time = Instant::now();
        socket.send_to(&req, &dest_addr)?;

        // Vòng lặp đọc gói tin trả về cho tới khi khớp (pid, seq) hoặc hết timeout 2 giây
        let mut got_reply = false;
        while send_time.elapsed() < Duration::from_secs(2) {
            let mut raw_buf = [MaybeUninit::<u8>::uninit(); 1024];
            let Ok((n, _from)) = socket.recv_from(&mut raw_buf) else {
                break; // Hết thời gian chờ (Timeout)
            };

            // SAFETY: recv_from đã khởi tạo đúng `n` byte đầu tiên của raw_buf
            let buf: &[u8] =
                unsafe { std::slice::from_raw_parts(raw_buf.as_ptr() as *const u8, n) };

            // Raw Socket trả về nguyên gói IPv4: độ dài IP Header = (byte 0 & 0x0F) * 4 byte
            if buf.len() < 20 {
                continue;
            }
            let ihl = ((buf[0] & 0x0F) as usize) * 4;
            let ip_ttl = buf[8]; // Trường TTL nằm ở byte thứ 8 của IPv4 Header
            let src_ip = Ipv4Addr::new(buf[12], buf[13], buf[14], buf[15]);

            if buf.len() < ihl + 8 {
                continue;
            }
            let icmp = &buf[ihl..];
            let icmp_type = icmp[0];
            let icmp_code = icmp[1];
            let reply_id = u16::from_be_bytes([icmp[4], icmp[5]]);
            let reply_seq = u16::from_be_bytes([icmp[6], icmp[7]]);

            if icmp_type == ICMP_ECHO_REPLY && icmp_code == 0 && reply_id == pid && reply_seq == seq
            {
                let rtt_ms = send_time.elapsed().as_secs_f64() * 1000.0;
                println!(
                    "  Reply tu {src_ip}: bytes={} seq={seq} ttl={ip_ttl} time={rtt_ms:.2} ms",
                    icmp.len() - 8
                );
                received += 1;
                rtts_ms.push(rtt_ms);
                got_reply = true;
                break;
            }
        }

        if !got_reply {
            println!("  Request timed out (seq={seq})");
        }

        if seq < count {
            std::thread::sleep(Duration::from_secs(1));
        }
    }

    // In thống kê tổng kết giống lệnh ping hệ thống
    let loss_pct = ((count - received) as f64 / count as f64) * 100.0;
    println!("\n--- Thong ke Ping cho {dest_ip} ---");
    println!("  Da gui: {count}, Da nhan: {received}, Mat goi: {loss_pct:.0}%");
    if !rtts_ms.is_empty() {
        let min = rtts_ms.iter().copied().fold(f64::INFINITY, f64::min);
        let max = rtts_ms.iter().copied().fold(0.0_f64, f64::max);
        let avg = rtts_ms.iter().sum::<f64>() / (rtts_ms.len() as f64);
        println!("  RTT min/avg/max = {min:.2} / {avg:.2} / {max:.2} ms");
    }

    Ok(())
}

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = env::args().skip(1).collect();
    let target = args.first().map(String::as_str).unwrap_or("1.1.1.1");
    let count: u16 = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(4);

    run_ping(target, count)
}

// 4. Chạy và kiểm tra
// Lưu ý quan trọng: Mở PowerShell với quyền Administrator (Chuột phải vào PowerShell $\rightarrow$ Run as administrator) vì Windows yêu cầu quyền Admin để mở Raw Socket ICMPV4.
// # Ping Cloudflare 1.1.1.1 (mặc định 4 gói)
// cargo run -- 1.1.1.1

// # Hoặc ping tên miền (tự phân giải DNS -> IPv4)
// cargo run -- google.com 4

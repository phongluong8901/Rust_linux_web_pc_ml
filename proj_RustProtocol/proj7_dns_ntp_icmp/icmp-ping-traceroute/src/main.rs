// Sang Bước 2 (bước cuối của icmp-ping-traceroute & Nhóm 7): bổ sung chế độ traceroute (trace) — tăng dần IP TTL từ 1..30 qua socket.set_ttl(), gửi 3 gói thăm dò (probe) ở mỗi bước nhảy (hop), bóc gói ICMP Time Exceeded (Type = 11) để lấy IP từng router trung gian và đối chiếu ngược pid/seq bên trong gói gốc cho tới khi chạm đích (ICMP Echo Reply Type = 0).

use socket2::{Domain, Protocol, SockAddr, Socket, Type};
use std::env;
use std::error::Error;
use std::mem::MaybeUninit;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, ToSocketAddrs};
use std::time::{Duration, Instant};

const ICMP_ECHO_REPLY: u8 = 0;
const ICMP_ECHO_REQUEST: u8 = 8;
const ICMP_TIME_EXCEEDED: u8 = 11; // [M] Router trả về khi TTL giảm về 0 trên đường đi

fn icmp_checksum(data: &[u8]) -> u16 {
    let mut sum: u32 = 0;
    let mut chunks = data.chunks_exact(2);

    for chunk in &mut chunks {
        sum += u16::from_be_bytes([chunk[0], chunk[1]]) as u32;
    }
    if let Some(&rem) = chunks.remainder().first() {
        sum += (rem as u32) << 8;
    }

    while (sum >> 16) != 0 {
        sum = (sum & 0xFFFF) + (sum >> 16);
    }

    !(sum as u16)
}

fn build_echo_request(id: u16, seq: u16, payload: &[u8]) -> Vec<u8> {
    let mut packet = Vec::with_capacity(8 + payload.len());
    packet.push(ICMP_ECHO_REQUEST);
    packet.push(0);
    packet.extend_from_slice(&[0, 0]);
    packet.extend_from_slice(&id.to_be_bytes());
    packet.extend_from_slice(&seq.to_be_bytes());
    packet.extend_from_slice(payload);

    let csum = icmp_checksum(&packet);
    let csum_bytes = csum.to_be_bytes();
    packet[2] = csum_bytes[0];
    packet[3] = csum_bytes[1];
    packet
}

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

// [M] Mở Raw Socket ICMPv4 dùng chung cho cả ping và traceroute
fn open_icmp_socket(timeout: Duration) -> Result<Socket, Box<dyn Error>> {
    // [M]
    let socket = Socket::new(Domain::IPV4, Type::RAW, Some(Protocol::ICMPV4)).map_err(|e| {
        format!("Khong the mo Raw Socket ({e}). Hay chay PowerShell voi quyen Administrator (hoac sudo tren Linux)!")
    })?;
    socket.set_read_timeout(Some(timeout))?;
    Ok(socket)
}

fn run_ping(target: &str, count: u16) -> Result<(), Box<dyn Error>> {
    let dest_ip = resolve_ipv4(target)?;
    let dest_addr = SockAddr::from(SocketAddr::new(IpAddr::V4(dest_ip), 0));
    let socket = open_icmp_socket(Duration::from_secs(2))?; // [M]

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

        let mut got_reply = false;
        while send_time.elapsed() < Duration::from_secs(2) {
            let mut raw_buf = [MaybeUninit::<u8>::uninit(); 1024];
            let Ok((n, _from)) = socket.recv_from(&mut raw_buf) else {
                break;
            };

            let buf: &[u8] =
                unsafe { std::slice::from_raw_parts(raw_buf.as_ptr() as *const u8, n) };

            if buf.len() < 20 {
                continue;
            }
            let ihl = ((buf[0] & 0x0F) as usize) * 4;
            let ip_ttl = buf[8];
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

// [M] Kết quả nhận được cho 1 gói thăm dò (probe) của traceroute
enum ProbeResult {
    // [M]
    TimeExceeded(Ipv4Addr, f64), // [M] Router trung gian trả về ICMP Type 11
    ReachedDest(Ipv4Addr, f64),  // [M] Đích cuối trả về ICMP Type 0 (Echo Reply)
    Timeout,                     // [M] Router chặn ICMP hoặc mất gói
} // [M]

// [M] Gửi 1 gói ICMP Echo Request với TTL đã cấu hình và chờ bắt Time Exceeded hoặc Echo Reply
fn send_trace_probe(
    // [M]
    socket: &Socket,
    dest_addr: &SockAddr,
    pid: u16,
    seq: u16,
) -> Result<ProbeResult, Box<dyn Error>> {
    let req = build_echo_request(pid, seq, b"rust-traceroute");
    let send_time = Instant::now();
    socket.send_to(&req, dest_addr)?;

    let timeout = Duration::from_secs(2);
    while send_time.elapsed() < timeout {
        let mut raw_buf = [MaybeUninit::<u8>::uninit(); 1024];
        let Ok((n, _)) = socket.recv_from(&mut raw_buf) else {
            break;
        };

        let buf: &[u8] = unsafe { std::slice::from_raw_parts(raw_buf.as_ptr() as *const u8, n) };
        if buf.len() < 20 {
            continue;
        }
        let ihl = ((buf[0] & 0x0F) as usize) * 4;
        let src_ip = Ipv4Addr::new(buf[12], buf[13], buf[14], buf[15]);
        if buf.len() < ihl + 8 {
            continue;
        }

        let icmp = &buf[ihl..];
        let icmp_type = icmp[0];
        let rtt_ms = send_time.elapsed().as_secs_f64() * 1000.0;

        // Trường hợp 1: Đã tới đích -> nhận Echo Reply (Type 0) khớp (pid, seq)
        if icmp_type == ICMP_ECHO_REPLY {
            let reply_id = u16::from_be_bytes([icmp[4], icmp[5]]);
            let reply_seq = u16::from_be_bytes([icmp[6], icmp[7]]);
            if reply_id == pid && reply_seq == seq {
                return Ok(ProbeResult::ReachedDest(src_ip, rtt_ms));
            }
        }

        // Trường hợp 2: Router trung gian -> nhận Time Exceeded (Type 11)
        // Payload của Type 11 (bắt đầu từ icmp[8]) chứa lại: [IPv4 Header gốc] + [8 byte đầu ICMP gốc]
        if icmp_type == ICMP_TIME_EXCEEDED && icmp.len() >= 8 + 20 + 8 {
            let orig_ip = &icmp[8..];
            let orig_ihl = ((orig_ip[0] & 0x0F) as usize) * 4;
            if orig_ip.len() >= orig_ihl + 8 {
                let orig_icmp = &orig_ip[orig_ihl..];
                let orig_id = u16::from_be_bytes([orig_icmp[4], orig_icmp[5]]);
                let orig_seq = u16::from_be_bytes([orig_icmp[6], orig_icmp[7]]);
                if orig_id == pid && orig_seq == seq {
                    return Ok(ProbeResult::TimeExceeded(src_ip, rtt_ms));
                }
            }
        }
    }

    Ok(ProbeResult::Timeout)
}

// [M] Công cụ Traceroute: tăng dần TTL từ 1..max_hops, mỗi hop bắn 3 gói thăm dò
fn run_traceroute(target: &str, max_hops: u32) -> Result<(), Box<dyn Error>> {
    // [M]
    let dest_ip = resolve_ipv4(target)?;
    let dest_addr = SockAddr::from(SocketAddr::new(IpAddr::V4(dest_ip), 0));
    let socket = open_icmp_socket(Duration::from_secs(2))?;

    let pid = (std::process::id() & 0xFFFF) as u16;
    let mut seq = 1_u16;

    println!("TRACEROUTE toi {target} ({dest_ip}), toi da {max_hops} hops:\n");

    for ttl in 1..=max_hops {
        // Ép trường IP_TTL của gói tin gửi đi bằng đúng số hop hiện tại
        socket.set_ttl(ttl)?;

        let mut hop_ip: Option<Ipv4Addr> = None;
        let mut reached = false;
        let mut rtt_strs = Vec::with_capacity(3);

        for _ in 0..3 {
            match send_trace_probe(&socket, &dest_addr, pid, seq)? {
                ProbeResult::TimeExceeded(ip, rtt) => {
                    hop_ip = Some(ip);
                    rtt_strs.push(format!("{rtt:>6.2} ms"));
                }
                ProbeResult::ReachedDest(ip, rtt) => {
                    hop_ip = Some(ip);
                    reached = true;
                    rtt_strs.push(format!("{rtt:>6.2} ms"));
                }
                ProbeResult::Timeout => {
                    rtt_strs.push("      *  ".to_string());
                }
            }
            seq = seq.wrapping_add(1);
        }

        let ip_label = hop_ip
            .map(|ip| ip.to_string())
            .unwrap_or_else(|| "Request timed out".to_string());
        println!(
            "{ttl:>2}  {}  {}  {}   {ip_label}",
            rtt_strs[0], rtt_strs[1], rtt_strs[2]
        );

        if reached {
            println!("\n[TRACEROUTE DONE] Da cham dich {dest_ip} sau {ttl} hops.");
            break;
        }
    }

    Ok(())
}

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = env::args().skip(1).collect();
    let mode = args.first().map(String::as_str).unwrap_or("help");

    match mode {
        // [M] Hỗ trợ 2 chế độ: ping và trace
        "ping" => {
            let target = args.get(1).map(String::as_str).unwrap_or("1.1.1.1");
            let count: u16 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(4);
            run_ping(target, count)?;
        }
        "trace" => {
            let target = args.get(1).map(String::as_str).unwrap_or("1.1.1.1");
            let max_hops: u32 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(30);
            run_traceroute(target, max_hops)?;
        }
        _ => {
            println!("Cach dung (chay voi quyen Administrator / sudo):");
            println!("  1) Ping       : cargo run -- ping <host> [count]");
            println!("  2) Traceroute : cargo run -- trace <host> [max_hops]");
        }
    }

    Ok(())
}

// 2. Chạy và kiểm tra traceroute
// (Mở PowerShell bằng Run as administrator)
// # 1. Dò đường đi tới 1.1.1.1 (tối đa 20 hops)
// cargo run -- trace 1.1.1.1 20

// # 2. Dò đường đi tới google.com
// cargo run -- trace google.com 20

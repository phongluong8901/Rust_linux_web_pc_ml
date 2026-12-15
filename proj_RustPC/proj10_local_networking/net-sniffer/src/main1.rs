use std::env;
use std::error::Error;
use std::mem::{size_of, zeroed};
use std::net::{Ipv4Addr, UdpSocket};
use windows::Win32::Networking::WinSock::{
    bind,
    closesocket,
    recv,
    WSACleanup,
    WSAGetLastError,
    WSAIoctl,
    WSASocketW,
    WSAStartup,
    AF_INET,
    IN_ADDR,
    IN_ADDR_0,
    IPPROTO_IP,
    SEND_RECV_FLAGS,
    SOCKADDR,
    SOCKADDR_IN,
    SOCKET,
    SOCKET_ERROR,
    SOCK_RAW,
    WSADATA,
    WSA_FLAG_OVERLAPPED, // [M] Bỏ INVALID_SOCKET
};

const SIO_RCVALL_CODE: u32 = 0x9800_0001;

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

        // [M] Giải nén Result<SOCKET, Error> từ WSASocketW của windows 0.58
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

        let rcvall_mode: u32 = 1; // [M] Bỏ mut không cần thiết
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

fn inspect_ipv4_packet(pkt: &[u8], packet_num: u64) {
    if pkt.len() < 20 {
        return;
    }

    let version = pkt[0] >> 4;
    if version != 4 {
        return;
    }

    let ihl = ((pkt[0] & 0x0F) as usize) * 4;
    if pkt.len() < ihl {
        return;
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
                return;
            }
            let src_port = u16::from_be_bytes([payload[0], payload[1]]);
            let dst_port = u16::from_be_bytes([payload[2], payload[3]]);
            let tcp_hdr_len = ((payload[12] >> 4) as usize) * 4;
            let flags = payload[13];
            let app_bytes = payload.len().saturating_sub(tcp_hdr_len);

            println!(
                "#{:<6} | TCP  | {:>15}:{:<5} -> {:>15}:{:<5} | TTL:{:<3} | Len:{:<4} | Data:{:<4} | {}",
                packet_num,
                src_ip,
                src_port,
                dst_ip,
                dst_port,
                ttl,
                total_len,
                app_bytes,
                format_tcp_flags(flags)
            );
        }
        17 => {
            if payload.len() < 8 {
                return;
            }
            let src_port = u16::from_be_bytes([payload[0], payload[1]]);
            let dst_port = u16::from_be_bytes([payload[2], payload[3]]);
            let udp_len = u16::from_be_bytes([payload[4], payload[5]]) as usize;
            let app_bytes = udp_len.saturating_sub(8);

            println!(
                "#{:<6} | UDP  | {:>15}:{:<5} -> {:>15}:{:<5} | TTL:{:<3} | Len:{:<4} | Data:{:<4}",
                packet_num, src_ip, src_port, dst_ip, dst_port, ttl, total_len, app_bytes
            );
        }
        1 => {
            if payload.len() < 4 {
                return;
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
        }
        other => {
            println!(
                "#{:<6} | P:{:<2} | {:>21} -> {:>21} | TTL:{:<3} | Len:{:<4}",
                packet_num, other, src_ip, dst_ip, ttl, total_len
            );
        }
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    let local_ip: Ipv4Addr = match env::args().nth(1) {
        Some(arg) => arg.parse()?,
        None => detect_local_ipv4()?,
    };

    let guard = open_sniffer_socket(local_ip)?;
    println!("[NET-SNIFFER] Dang bat goi tin IPv4 tren card mang: {local_ip}");
    println!("[NET-SNIFFER] Nhan Ctrl+C de dung.\n");

    let mut buf = vec![0_u8; 65535];
    let mut packet_num = 0_u64;

    loop {
        let received = unsafe { recv(guard.sock, &mut buf, SEND_RECV_FLAGS(0)) };
        if received <= 0 {
            continue;
        }
        packet_num += 1;
        inspect_ipv4_packet(&buf[..received as usize], packet_num);
    }
}

// 4. Chạy và kiểm tra
// Lưu ý: Windows chỉ cho phép mở Raw Socket (SIO_RCVALL) trong cửa sổ PowerShell chạy với quyền Administrator.
// # Mở PowerShell dưới quyền Administrator tại thư mục net-sniffer rồi chạy:
// cargo run
// Mở một cửa sổ thứ hai gõ ping 1.1.1.1 hoặc tải lại một trang web bất kỳ trên trình duyệt: Terminal net-sniffer sẽ cuộn liên tục các gói ICMP Echo Request/Reply, UDP (cổng 53 DNS / 443 QUIC) và TCP ([SYN], [SYN,ACK], [PSH,ACK]).

// 2. Chạy lại bằng PowerShell quyền Administrator
// Start-Process powershell -Verb RunAs -ArgumentList "-NoExit", "-Command", "Set-Location '$PWD'; cargo run"
// Chạy lên xanh rồi gõ ping 1.1.1.1 ở cửa sổ thường để xem gói ICMP đổ về;

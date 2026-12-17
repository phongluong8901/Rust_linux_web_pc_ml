// Sang Bước 3 (bước cuối của socks5-proxy): hiện thực UDP ASSOCIATE (CMD 0x03) chuẩn RFC 1928 — mở cổng UDP Relay song song với kết nối điều khiển TCP, tự động bóc/đóng gói SOCKS5 UDP Header ([RSV 2B][FRAG 1B][ATYP][ADDR][PORT][DATA]), kèm chế độ test-udp tích hợp bắn truy vấn DNS thật tới 8.8.8.8:53 qua SOCKS5 UDP để kiểm chứng ngay trên PowerShell.

use std::env;
use std::error::Error;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr}; // [M] Thêm IpAddr cho UDP Relay
use std::sync::Arc;
use tokio::io::{self, AsyncReadExt, AsyncWriteExt};
use tokio::net::{lookup_host, TcpListener, TcpStream, UdpSocket}; // [M] Thêm UdpSocket và lookup_host

const SOCKS_VERSION: u8 = 0x05;

const METHOD_NO_AUTH: u8 = 0x00;
const METHOD_USER_PASS: u8 = 0x02;
const METHOD_NO_ACCEPTABLE: u8 = 0xFF;

const AUTH_SUBNEG_VERSION: u8 = 0x01;
const AUTH_SUCCESS: u8 = 0x00;
const AUTH_FAILURE: u8 = 0x01;

const CMD_CONNECT: u8 = 0x01;
const CMD_UDP_ASSOCIATE: u8 = 0x03; // [M] Lệnh mở kênh chuyển tiếp UDP (RFC 1928)

const ATYP_IPV4: u8 = 0x01;
const ATYP_DOMAIN: u8 = 0x03;
const ATYP_IPV6: u8 = 0x04;

const REP_SUCCEEDED: u8 = 0x00;
const REP_GENERAL_FAILURE: u8 = 0x01;
const REP_CONNECTION_REFUSED: u8 = 0x05;
const REP_COMMAND_NOT_SUPPORTED: u8 = 0x07;
const REP_ADDR_TYPE_NOT_SUPPORTED: u8 = 0x08;

#[derive(Clone)]
struct AuthConfig {
    username: String,
    password: String,
}

async fn send_reply(
    stream: &mut TcpStream,
    rep: u8,
    bind_addr: SocketAddr,
) -> io::Result<()> {
    let mut resp = Vec::with_capacity(22);
    resp.push(SOCKS_VERSION);
    resp.push(rep);
    resp.push(0x00);

    match bind_addr {
        SocketAddr::V4(v4) => {
            resp.push(ATYP_IPV4);
            resp.extend_from_slice(&v4.ip().octets());
            resp.extend_from_slice(&v4.port().to_be_bytes());
        }
        SocketAddr::V6(v6) => {
            resp.push(ATYP_IPV6);
            resp.extend_from_slice(&v6.ip().octets());
            resp.extend_from_slice(&v6.port().to_be_bytes());
        }
    }

    stream.write_all(&resp).await?;
    stream.flush().await
}

async fn authenticate_user_pass(
    client: &mut TcpStream,
    expected: &AuthConfig,
) -> Result<String, Box<dyn Error + Send + Sync>> {
    let ver = client.read_u8().await?;
    if ver != AUTH_SUBNEG_VERSION {
        client.write_all(&[AUTH_SUBNEG_VERSION, AUTH_FAILURE]).await?;
        return Err(format!("Phien ban RFC 1929 khong hop le: {ver}").into());
    }

    let ulen = client.read_u8().await? as usize;
    let mut uname_buf = vec![0u8; ulen];
    client.read_exact(&mut uname_buf).await?;
    let username = String::from_utf8(uname_buf)?;

    let plen = client.read_u8().await? as usize;
    let mut pass_buf = vec![0u8; plen];
    client.read_exact(&mut pass_buf).await?;
    let password = String::from_utf8(pass_buf)?;

    if username == expected.username && password == expected.password {
        client.write_all(&[AUTH_SUBNEG_VERSION, AUTH_SUCCESS]).await?;
        client.flush().await?;
        Ok(username)
    } else {
        client.write_all(&[AUTH_SUBNEG_VERSION, AUTH_FAILURE]).await?;
        client.flush().await?;
        Err(format!("Sai tai khoan/mat khau cho user '{username}'").into())
    }
}

// [M] Giải mã gói SOCKS5 UDP: [RSV 2B][FRAG 1B][ATYP][DST.ADDR][DST.PORT][PAYLOAD]
async fn parse_socks5_udp(packet: &[u8]) -> Option<(SocketAddr, &[u8])> { // [M]
    if packet.len() < 10 || packet[0] != 0 || packet[1] != 0 || packet[2] != 0 { // [M] Chỉ hỗ trợ FRAG = 0
        return None;
    }
    let atyp = packet[3];
    let (target_addr, header_len) = match atyp {
        ATYP_IPV4 => {
            let ip = Ipv4Addr::new(packet[4], packet[5], packet[6], packet[7]);
            let port = u16::from_be_bytes([packet[8], packet[9]]);
            (SocketAddr::new(IpAddr::V4(ip), port), 10)
        }
        ATYP_DOMAIN => {
            let len = packet[4] as usize;
            if packet.len() < 5 + len + 2 {
                return None;
            }
            let domain = std::str::from_utf8(&packet[5..5 + len]).ok()?;
            let port = u16::from_be_bytes([packet[5 + len], packet[6 + len]]);
            let resolved = lookup_host((domain, port)).await.ok()?.next()?;
            (resolved, 7 + len)
        }
        ATYP_IPV6 => {
            if packet.len() < 22 {
                return None;
            }
            let mut octets = [0u8; 16];
            octets.copy_from_slice(&packet[4..20]);
            let port = u16::from_be_bytes([packet[20], packet[21]]);
            (SocketAddr::new(IpAddr::V6(Ipv6Addr::from(octets)), port), 22)
        }
        _ => return None,
    };
    Some((target_addr, &packet[header_len..]))
}

// [M] Đóng gói SOCKS5 UDP Header cho gói tin phản hồi từ đích trả về Client
fn wrap_socks5_udp(src: SocketAddr, payload: &[u8]) -> Vec<u8> { // [M]
    let mut out = Vec::with_capacity(22 + payload.len());
    out.extend_from_slice(&[0x00, 0x00, 0x00]); // RSV (2B) + FRAG (1B = 0)
    match src {
        SocketAddr::V4(v4) => {
            out.push(ATYP_IPV4);
            out.extend_from_slice(&v4.ip().octets());
            out.extend_from_slice(&v4.port().to_be_bytes());
        }
        SocketAddr::V6(v6) => {
            out.push(ATYP_IPV6);
            out.extend_from_slice(&v6.ip().octets());
            out.extend_from_slice(&v6.port().to_be_bytes());
        }
    }
    out.extend_from_slice(payload);
    out
}

// [M] Vòng lặp UDP ASSOCIATE: giữ sống theo kết nối TCP điều khiển, chuyển tiếp UDP 2 chiều
async fn handle_udp_associate( // [M]
    mut client_tcp: TcpStream,
    peer: SocketAddr,
    auth_user: &str,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let bind_ip = client_tcp.local_addr()?.ip();
    let udp_socket = UdpSocket::bind(SocketAddr::new(bind_ip, 0)).await?;
    let relay_addr = udp_socket.local_addr()?;

    // Báo cho Client biết cổng UDP Relay vừa mở
    send_reply(&mut client_tcp, REP_SUCCEEDED, relay_addr).await?;
    println!("[UDP ASSOC | {auth_user}] {peer} -> mo cong UDP Relay tai {relay_addr}");

    let mut client_udp_addr: Option<SocketAddr> = None;
    let mut udp_buf = [0u8; 65535];
    let mut tcp_buf = [0u8; 16];

    loop {
        tokio::select! {
            // Theo dõi kết nối TCP điều khiển: theo RFC 1928, khi TCP đóng -> hủy UDP Relay ngay
            tcp_res = client_tcp.read(&mut tcp_buf) => {
                match tcp_res {
                    Ok(0) | Err(_) => {
                        println!("[UDP CLOSED | {auth_user}] {peer} dong kenh dieu khien TCP.");
                        break;
                    }
                    Ok(_) => {}
                }
            }
            // Xử lý gói tin UDP đi qua cổng Relay
            Ok((n, src)) = udp_socket.recv_from(&mut udp_buf) => {
                let is_from_client = match client_udp_addr {
                    Some(addr) => src == addr,
                    None => {
                        // Ghi nhận địa chỉ UDP thực tế của Client ở gói đầu tiên (cùng IP với kết nối TCP)
                        if src.ip() == peer.ip() {
                            client_udp_addr = Some(src);
                            true
                        } else {
                            false
                        }
                    }
                };

                if is_from_client {
                    if let Some((target, payload)) = parse_socks5_udp(&udp_buf[..n]).await {
                        let _ = udp_socket.send_to(payload, target).await;
                        println!("[UDP ->] {src} -> {target} ({} B)", payload.len());
                    }
                } else if let Some(c_addr) = client_udp_addr {
                    let wrapped = wrap_socks5_udp(src, &udp_buf[..n]);
                    let _ = udp_socket.send_to(&wrapped, c_addr).await;
                    println!("[UDP <-] {src} -> {c_addr} ({n} B)");
                }
            }
        }
    }
    Ok(())
}

async fn handle_client(
    mut client: TcpStream,
    auth: Option<Arc<AuthConfig>>,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let peer = client.peer_addr()?;

    // --- GIAI ĐOẠN 1: HANDSHAKE ---
    let mut header = [0u8; 2];
    client.read_exact(&mut header).await?;
    if header[0] != SOCKS_VERSION {
        return Err(format!("Phien ban SOCKS khong hop le tu {peer}: {}", header[0]).into());
    }

    let nmethods = header[1] as usize;
    let mut methods = vec![0u8; nmethods];
    client.read_exact(&mut methods).await?;

    let auth_user = if let Some(ref cfg) = auth {
        if !methods.contains(&METHOD_USER_PASS) {
            client.write_all(&[SOCKS_VERSION, METHOD_NO_ACCEPTABLE]).await?;
            return Err(format!("Client {peer} khong ho tro Username/Password Auth").into());
        }
        client.write_all(&[SOCKS_VERSION, METHOD_USER_PASS]).await?;
        client.flush().await?;
        let user = authenticate_user_pass(&mut client, cfg).await?;
        format!("user={user}")
    } else {
        if !methods.contains(&METHOD_NO_AUTH) {
            client.write_all(&[SOCKS_VERSION, METHOD_NO_ACCEPTABLE]).await?;
            return Err(format!("Client {peer} khong ho tro No-Auth").into());
        }
        client.write_all(&[SOCKS_VERSION, METHOD_NO_AUTH]).await?;
        client.flush().await?;
        "no-auth".to_string()
    };

    // --- GIAI ĐOẠN 2: ĐỌC YÊU CẦU KẾT NỐI ---
    let mut req_head = [0u8; 4];
    client.read_exact(&mut req_head).await?;
    if req_head[0] != SOCKS_VERSION {
        return Err("Sai phien ban trong goi Request".into());
    }

    let cmd = req_head[1];
    let atyp = req_head[3];
    let dummy_addr: SocketAddr = "0.0.0.0:0".parse().unwrap();

    // Đọc địa chỉ đích (dùng cho CONNECT; với UDP ASSOCIATE cũng cần đọc hết để không kẹt luồng TCP)
    let target_host = match atyp {
        ATYP_IPV4 => {
            let mut ip = [0u8; 4];
            client.read_exact(&mut ip).await?;
            Ipv4Addr::from(ip).to_string()
        }
        ATYP_DOMAIN => {
            let len = client.read_u8().await? as usize;
            let mut domain = vec![0u8; len];
            client.read_exact(&mut domain).await?;
            String::from_utf8(domain)?
        }
        ATYP_IPV6 => {
            let mut ip = [0u8; 16];
            client.read_exact(&mut ip).await?;
            format!("[{}]", Ipv6Addr::from(ip))
        }
        _ => {
            send_reply(&mut client, REP_ADDR_TYPE_NOT_SUPPORTED, dummy_addr).await?;
            return Err(format!("ATYP 0x{atyp:02X} khong hop le").into());
        }
    };
    let target_port = client.read_u16().await?;

    // [M] Định tuyến theo lệnh: CONNECT (0x01) hoặc UDP ASSOCIATE (0x03)
    match cmd { // [M]
        CMD_CONNECT => {
            let target_addr = format!("{target_host}:{target_port}");
            println!("[CONNECT | {auth_user}] {peer} -> {target_addr}");

            let mut target = match TcpStream::connect(&target_addr).await {
                Ok(s) => s,
                Err(e) => {
                    let rep = if e.kind() == io::ErrorKind::ConnectionRefused {
                        REP_CONNECTION_REFUSED
                    } else {
                        REP_GENERAL_FAILURE
                    };
                    send_reply(&mut client, rep, dummy_addr).await?;
                    return Err(format!("Khong the ket noi toi {target_addr}: {e}").into());
                }
            };

            let local_bind = target.local_addr().unwrap_or(dummy_addr);
            send_reply(&mut client, REP_SUCCEEDED, local_bind).await?;

            let (up_bytes, down_bytes) = io::copy_bidirectional(&mut client, &mut target).await?;
            println!(
                "[CLOSED  | {auth_user}] {peer} <-> {target_addr} | Up: {up_bytes} B | Down: {down_bytes} B"
            );
            Ok(())
        }
        CMD_UDP_ASSOCIATE => handle_udp_associate(client, peer, &auth_user).await, // [M]
        _ => {
            send_reply(&mut client, REP_COMMAND_NOT_SUPPORTED, dummy_addr).await?;
            Err(format!("CMD 0x{cmd:02X} khong duoc ho tro").into())
        }
    }
}

// [M] Client test tích hợp: mở UDP ASSOCIATE và gửi truy vấn DNS thật (example.com) tới 8.8.8.8:53 qua Proxy
async fn run_udp_test(proxy_addr: SocketAddr) -> Result<(), Box<dyn Error>> { // [M]
    let mut tcp = TcpStream::connect(proxy_addr).await?;
    // 1. Handshake No-Auth
    tcp.write_all(&[SOCKS_VERSION, 0x01, METHOD_NO_AUTH]).await?;
    let mut hs = [0u8; 2];
    tcp.read_exact(&mut hs).await?;
    if hs != [SOCKS_VERSION, METHOD_NO_AUTH] {
        return Err("Proxy yeu cau xac thuc hoac tu choi No-Auth".into());
    }

    // 2. Gửi yêu cầu UDP ASSOCIATE 0.0.0.0:0
    tcp.write_all(&[SOCKS_VERSION, CMD_UDP_ASSOCIATE, 0x00, ATYP_IPV4, 0, 0, 0, 0, 0, 0])
        .await?;
    let mut rep = [0u8; 10];
    tcp.read_exact(&mut rep).await?;
    if rep[1] != REP_SUCCEEDED {
        return Err(format!("UDP ASSOCIATE that bai, ma loi: 0x{:02X}", rep[1]).into());
    }
    let relay_ip = Ipv4Addr::new(rep[4], rep[5], rep[6], rep[7]);
    let relay_port = u16::from_be_bytes([rep[8], rep[9]]);
    let relay_addr = SocketAddr::new(IpAddr::V4(relay_ip), relay_port);
    println!("[TEST-UDP] Da nhan cong UDP Relay tu Proxy: {relay_addr}");

    // 3. Tạo gói truy vấn DNS chuẩn (hỏi bản ghi A cho "example.com") và bọc SOCKS5 UDP Header
    let dns_query: [u8; 29] = [
        0x12, 0x34, 0x01, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, // DNS Header
        7, b'e', b'x', b'a', b'm', b'p', b'l', b'e', 3, b'c', b'o', b'm', 0,    // QNAME: example.com
        0x00, 0x01, 0x00, 0x01,                                                 // QTYPE=A, QCLASS=IN
    ];
    let dns_server: SocketAddr = "8.8.8.8:53".parse()?;
    let packet = wrap_socks5_udp(dns_server, &dns_query);

    let udp = UdpSocket::bind("127.0.0.1:0").await?;
    udp.send_to(&packet, relay_addr).await?;
    println!("[TEST-UDP] Da gui DNS query 'example.com' -> 8.8.8.8:53 qua Proxy...");

    let mut resp_buf = [0u8; 1024];
    let (n, _) = tokio::time::timeout(
        std::time::Duration::from_secs(3),
        udp.recv_from(&mut resp_buf),
    )
    .await??;

    if let Some((from, dns_resp)) = parse_socks5_udp(&resp_buf[..n]).await {
        println!(
            "[TEST-UDP OK] Nhan phan hoi DNS tu {from} ({} byte) | TxID=0x{:02X}{:02X}",
            dns_resp.len(),
            dns_resp[0],
            dns_resp[1]
        );
    }
    Ok(())
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = env::args().skip(1).collect();
    let mut bind_addr: SocketAddr = "127.0.0.1:1080".parse()?;
    let mut auth: Option<Arc<AuthConfig>> = None;

    // [M] Chế độ chạy test UDP ASSOCIATE: `cargo run -- test-udp [127.0.0.1:1080]`
    if args.first().map(String::as_str) == Some("test-udp") { // [M]
        let proxy: SocketAddr = args
            .get(1)
            .map(String::as_str)
            .unwrap_or("127.0.0.1:1080")
            .parse()?;
        return run_udp_test(proxy).await;
    }

    let mut i = 0;
    while i < args.len() {
        if args[i] == "--auth" {
            if let Some(pair) = args.get(i + 1) {
                if let Some((u, p)) = pair.split_once(':') {
                    auth = Some(Arc::new(AuthConfig {
                        username: u.to_string(),
                        password: p.to_string(),
                    }));
                }
                i += 2;
                continue;
            }
        } else if let Ok(addr) = args[i].parse::<SocketAddr>() {
            bind_addr = addr;
        }
        i += 1;
    }

    let listener = TcpListener::bind(bind_addr).await?;
    let auth_mode = if auth.is_some() { "RFC 1929 User/Pass: ON" } else { "No-Auth" };
    println!("[SOCKS5 PROXY] Dang lang nghe tai {bind_addr} ({auth_mode} | TCP + UDP ASSOCIATE)"); // [M]

    loop {
        let (stream, _) = listener.accept().await?;
        let auth_ref = auth.clone();
        tokio::spawn(async move {
            if let Err(e) = handle_client(stream, auth_ref).await {
                eprintln!("[SOCKS5 ERR] {e}");
            }
        });
    }
}

// 2. Chạy và kiểm tra UDP ASSOCIATE
// Terminal 1 (Chạy SOCKS5 Proxy):
// cargo run
// Terminal 2 (Chạy client test gửi truy vấn DNS qua SOCKS5 UDP):
// cargo run -- test-udp
// (Kết quả: [TEST-UDP OK] Nhan phan hoi DNS tu 8.8.8.8:53 (... byte) | TxID=0x1234.)

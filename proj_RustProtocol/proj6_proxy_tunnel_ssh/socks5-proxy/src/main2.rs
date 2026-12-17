// Sang Bước 2 của socks5-proxy: bổ sung xác thực Username/Password chuẩn RFC 1929 (Method 0x02) — bật linh hoạt qua tham số dòng lệnh --auth user:pass (nếu không truyền thì vẫn chạy No-Auth như Bước 1).

use std::env;
use std::error::Error;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc; // [M] Chia sẻ cấu hình Auth giữa các task kết nối
use tokio::io::{self, AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

const SOCKS_VERSION: u8 = 0x05;

const METHOD_NO_AUTH: u8 = 0x00;
const METHOD_USER_PASS: u8 = 0x02; // [M] Phương thức xác thực Username/Password (RFC 1929)
const METHOD_NO_ACCEPTABLE: u8 = 0xFF;

// [M] Hằng số cho bước Sub-negotiation của RFC 1929
const AUTH_SUBNEG_VERSION: u8 = 0x01; // [M]
const AUTH_SUCCESS: u8 = 0x00;        // [M]
const AUTH_FAILURE: u8 = 0x01;        // [M]

const CMD_CONNECT: u8 = 0x01;

const ATYP_IPV4: u8 = 0x01;
const ATYP_DOMAIN: u8 = 0x03;
const ATYP_IPV6: u8 = 0x04;

const REP_SUCCEEDED: u8 = 0x00;
const REP_GENERAL_FAILURE: u8 = 0x01;
const REP_CONNECTION_REFUSED: u8 = 0x05;
const REP_COMMAND_NOT_SUPPORTED: u8 = 0x07;
const REP_ADDR_TYPE_NOT_SUPPORTED: u8 = 0x08;

// [M] Lưu cặp tài khoản hợp lệ khi bật chế độ xác thực
#[derive(Clone)]
struct AuthConfig { // [M]
    username: String, // [M]
    password: String, // [M]
} // [M]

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

// [M] Thực hiện bước xác thực Username/Password theo đúng đặc tả RFC 1929
// Client gửi: [VER=0x01][ULEN (1B)][UNAME][PLEN (1B)][PASSWD]
// Server trả: [VER=0x01][STATUS (0x00 = OK, != 0x00 = Fail)]
async fn authenticate_user_pass( // [M]
    client: &mut TcpStream,
    expected: &AuthConfig,
) -> Result<String, Box<dyn Error + Send + Sync>> {
    let ver = client.read_u8().await?; // [M]
    if ver != AUTH_SUBNEG_VERSION { // [M]
        client.write_all(&[AUTH_SUBNEG_VERSION, AUTH_FAILURE]).await?; // [M]
        return Err(format!("Phien ban RFC 1929 khong hop le: {ver}").into()); // [M]
    } // [M]

    let ulen = client.read_u8().await? as usize; // [M]
    let mut uname_buf = vec![0u8; ulen]; // [M]
    client.read_exact(&mut uname_buf).await?; // [M]
    let username = String::from_utf8(uname_buf)?; // [M]

    let plen = client.read_u8().await? as usize; // [M]
    let mut pass_buf = vec![0u8; plen]; // [M]
    client.read_exact(&mut pass_buf).await?; // [M]
    let password = String::from_utf8(pass_buf)?; // [M]

    if username == expected.username && password == expected.password { // [M]
        client.write_all(&[AUTH_SUBNEG_VERSION, AUTH_SUCCESS]).await?; // [M]
        client.flush().await?; // [M]
        Ok(username) // [M]
    } else { // [M]
        client.write_all(&[AUTH_SUBNEG_VERSION, AUTH_FAILURE]).await?; // [M]
        client.flush().await?; // [M]
        Err(format!("Sai tai khoan/mat khau cho user '{username}'").into()) // [M]
    } // [M]
} // [M]

async fn handle_client(
    mut client: TcpStream,
    auth: Option<Arc<AuthConfig>>, // [M] Nhận cấu hình Auth (None = No-Auth, Some = bắt buộc User/Pass)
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

    // [M] Chọn phương thức xác thực theo cấu hình Server
    let auth_user = if let Some(ref cfg) = auth { // [M]
        if !methods.contains(&METHOD_USER_PASS) { // [M]
            client.write_all(&[SOCKS_VERSION, METHOD_NO_ACCEPTABLE]).await?; // [M]
            return Err(format!("Client {peer} khong ho tro Username/Password Auth").into()); // [M]
        } // [M]
        client.write_all(&[SOCKS_VERSION, METHOD_USER_PASS]).await?; // [M]
        client.flush().await?; // [M]
        let user = authenticate_user_pass(&mut client, cfg).await?; // [M]
        format!("user={user}") // [M]
    } else {
        if !methods.contains(&METHOD_NO_AUTH) {
            client.write_all(&[SOCKS_VERSION, METHOD_NO_ACCEPTABLE]).await?;
            return Err(format!("Client {peer} khong ho tro No-Auth").into());
        }
        client.write_all(&[SOCKS_VERSION, METHOD_NO_AUTH]).await?;
        client.flush().await?;
        "no-auth".to_string() // [M]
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

    if cmd != CMD_CONNECT {
        send_reply(&mut client, REP_COMMAND_NOT_SUPPORTED, dummy_addr).await?;
        return Err(format!("CMD 0x{cmd:02X} chua duoc ho tro").into());
    }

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
    let target_addr = format!("{target_host}:{target_port}");
    println!("[CONNECT | {auth_user}] {peer} -> {target_addr}"); // [M]

    // --- GIAI ĐOẠN 3: KẾT NỐI & CHUYỂN TIẾP 2 CHIỀU ---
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
        "[CLOSED  | {auth_user}] {peer} <-> {target_addr} | Up: {up_bytes} B | Down: {down_bytes} B" // [M]
    );
    Ok(())
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = env::args().skip(1).collect(); // [M]
    let mut bind_addr: SocketAddr = "127.0.0.1:1080".parse()?; // [M]
    let mut auth: Option<Arc<AuthConfig>> = None; // [M]

    // [M] Parse tham số: `[bind_addr]` và tùy chọn `--auth user:pass`
    let mut i = 0; // [M]
    while i < args.len() { // [M]
        if args[i] == "--auth" { // [M]
            if let Some(pair) = args.get(i + 1) { // [M]
                if let Some((u, p)) = pair.split_once(':') { // [M]
                    auth = Some(Arc::new(AuthConfig { // [M]
                        username: u.to_string(), // [M]
                        password: p.to_string(), // [M]
                    })); // [M]
                } // [M]
                i += 2; // [M]
                continue; // [M]
            } // [M]
        } else if let Ok(addr) = args[i].parse::<SocketAddr>() { // [M]
            bind_addr = addr; // [M]
        } // [M]
        i += 1; // [M]
    } // [M]

    let listener = TcpListener::bind(bind_addr).await?;
    let auth_mode = if auth.is_some() { "RFC 1929 User/Pass: ON" } else { "No-Auth" }; // [M]
    println!("[SOCKS5 PROXY] Dang lang nghe tai {bind_addr} ({auth_mode})"); // [M]

    loop {
        let (stream, _) = listener.accept().await?;
        let auth_ref = auth.clone(); // [M]
        tokio::spawn(async move {
            if let Err(e) = handle_client(stream, auth_ref).await {
                eprintln!("[SOCKS5 ERR] {e}");
            }
        });
    }
}

// 2. Chạy và kiểm tra RFC 1929 Auth
// Terminal 1 (Bật Proxy kèm xác thực):
// cargo run -- --auth admin:123456
// Terminal 2 (Test lần lượt: thiếu mật khẩu, sai mật khẩu, đúng mật khẩu):
// # 1. Không gửi mật khẩu -> bị từ chối (No acceptable authentication methods)
// curl.exe -I --socks5-hostname 127.0.0.1:1080 https://httpbin.org/ip

// # 2. Sai mật khẩu -> bị từ chối ở bước RFC 1929
// curl.exe -I --socks5-hostname 127.0.0.1:1080 -U admin:sai_pass https://httpbin.org/ip

// # 3. Đúng mật khẩu -> kết nối thành công!
// curl.exe --socks5-hostname 127.0.0.1:1080 -U admin:123456 https://httpbin.org/ip

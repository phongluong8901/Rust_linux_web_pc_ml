use std::env; // Đọc địa chỉ lắng nghe từ tham số dòng lệnh
use std::error::Error; // Kiểu lỗi tổng quát Box<dyn Error>
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr}; // Biểu diễn địa chỉ IPv4/IPv6
use tokio::io::{self, AsyncReadExt, AsyncWriteExt}; // Đọc/ghi byte và copy_bidirectional
use tokio::net::{TcpListener, TcpStream}; // Socket TCP bất đồng bộ

// Hằng số chuẩn theo RFC 1928
const SOCKS_VERSION: u8 = 0x05;

// Phương thức xác thực (Authentication Methods)
const METHOD_NO_AUTH: u8 = 0x00;
const METHOD_NO_ACCEPTABLE: u8 = 0xFF;

// Mã lệnh (Commands)
const CMD_CONNECT: u8 = 0x01;

// Loại địa chỉ đích (Address Types)
const ATYP_IPV4: u8 = 0x01;
const ATYP_DOMAIN: u8 = 0x03;
const ATYP_IPV6: u8 = 0x04;

// Mã phản hồi (Reply Codes)
const REP_SUCCEEDED: u8 = 0x00;
const REP_GENERAL_FAILURE: u8 = 0x01;
const REP_CONNECTION_REFUSED: u8 = 0x05;
const REP_COMMAND_NOT_SUPPORTED: u8 = 0x07;
const REP_ADDR_TYPE_NOT_SUPPORTED: u8 = 0x08;

// Gửi gói phản hồi SOCKS5 Reply chuẩn: [VER][REP][RSV=0][ATYP][BND.ADDR][BND.PORT]
async fn send_reply(
    stream: &mut TcpStream,
    rep: u8,
    bind_addr: SocketAddr,
) -> io::Result<()> {
    let mut resp = Vec::with_capacity(22);
    resp.push(SOCKS_VERSION);
    resp.push(rep);
    resp.push(0x00); // RSV luôn bằng 0x00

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

// Xử lý toàn bộ vòng đời 1 kết nối Client tới SOCKS5 Proxy
async fn handle_client(mut client: TcpStream) -> Result<(), Box<dyn Error + Send + Sync>> {
    let peer = client.peer_addr()?;

    // --- GIAI ĐOẠN 1: HANDSHAKE (Thỏa thuận phương thức xác thực) ---
    // Client gửi: [VER (1B)][NMETHODS (1B)][METHODS (1..255B)]
    let mut header = [0u8; 2];
    client.read_exact(&mut header).await?;
    if header[0] != SOCKS_VERSION {
        return Err(format!("Phien ban SOCKS khong hop le tu {peer}: {}", header[0]).into());
    }

    let nmethods = header[1] as usize;
    let mut methods = vec![0u8; nmethods];
    client.read_exact(&mut methods).await?;

    // Bước 1 chỉ hỗ trợ METHOD_NO_AUTH (0x00)
    if !methods.contains(&METHOD_NO_AUTH) {
        client
            .write_all(&[SOCKS_VERSION, METHOD_NO_ACCEPTABLE])
            .await?;
        return Err(format!("Client {peer} khong ho tro No-Auth").into());
    }
    client.write_all(&[SOCKS_VERSION, METHOD_NO_AUTH]).await?;

    // --- GIAI ĐOẠN 2: ĐỌC YÊU CẦU KẾT NỐI (Request) ---
    // Client gửi: [VER][CMD][RSV][ATYP][DST.ADDR][DST.PORT (2B BE)]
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
        return Err(format!("CMD 0x{cmd:02X} chua duoc ho tro o Buoc 1").into());
    }

    // Giải mã địa chỉ đích theo ATYP (IPv4 / Domain / IPv6)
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

    let target_port = client.read_u16().await?; // Port 16-bit Big-Endian
    let target_addr = format!("{target_host}:{target_port}");
    println!("[CONNECT] {peer} -> {target_addr}");

    // --- GIAI ĐOẠN 3: KẾT NỐI TỚI ĐÍCH & CHUYỂN TIẾP 2 CHIỀU ---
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

    // Báo thành công kèm địa chỉ cục bộ vừa mở tới đích
    let local_bind = target.local_addr().unwrap_or(dummy_addr);
    send_reply(&mut client, REP_SUCCEEDED, local_bind).await?;

    // Bơm dữ liệu song công giữa Client <-> Target cho tới khi 1 bên đóng kết nối
    let (up_bytes, down_bytes) = io::copy_bidirectional(&mut client, &mut target).await?;
    println!(
        "[CLOSED]  {peer} <-> {target_addr} | Up: {up_bytes} B | Down: {down_bytes} B"
    );
    Ok(())
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let bind_addr: SocketAddr = env::args()
        .nth(1)
        .unwrap_or_else(|| "127.0.0.1:1080".to_string())
        .parse()?;

    let listener = TcpListener::bind(bind_addr).await?;
    println!("[SOCKS5 PROXY] Dang lang nghe tai {bind_addr} (RFC 1928 - No-Auth + TCP CONNECT)");

    loop {
        let (stream, _) = listener.accept().await?;
        tokio::spawn(async move {
            if let Err(e) = handle_client(stream).await {
                eprintln!("[SOCKS5 ERR] {e}");
            }
        });
    }
}

// 4. Chạy và kiểm tra trên 2 cửa sổ PowerShell
// Terminal 1 (Chạy SOCKS5 Proxy):
// cargo run
// Terminal 2 (Test trực tiếp bằng curl.exe có sẵn trên Windows):
// # 1. Test phân giải tên miền từ phía Proxy (--socks5-hostname gửi ATYP_DOMAIN = 0x03)
// curl.exe -v --socks5-hostname 127.0.0.1:1080 https://httpbin.org/ip

// # 2. Test gửi trực tiếp IP (--socks5 gửi ATYP_IPV4 = 0x01)
// curl.exe -I --socks5 127.0.0.1:1080 https://1.1.1.1

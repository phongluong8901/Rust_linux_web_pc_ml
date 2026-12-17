use snow::{Builder, TransportState}; // Bắt tay Noise XX và mã hóa/giải mã gói IP ở Transport Mode
use std::env; // Đọc tham số dòng lệnh (server / client)
use std::error::Error; // Kiểu lỗi tổng quát Box<dyn Error>
use std::net::{Ipv4Addr, SocketAddr}; // Địa chỉ IPv4 ảo cho TUN và địa chỉ UDP tunnel
use std::sync::Arc; // Chia sẻ TUN device, UDP socket và trạng thái khóa Noise giữa các task
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio::sync::{Mutex, RwLock};
use tun_rs::{AsyncDevice, DeviceBuilder}; // Thiết bị mạng ảo TUN bất đồng bộ

const NOISE_PATTERN: &str = "Noise_XX_25519_ChaChaPoly_BLAKE2s";
const TUN_MTU: u16 = 1380; // Chừa dư phần overhead của UDP + Noise tag (~16 byte) để tránh phân mảnh
const MAX_PKT_LEN: usize = 65_535;

// =========================================================================
// 1. KHỞI TẠO CARD MẠNG ẢO LAYER 3 (TUN)
// =========================================================================
async fn create_tun_device(
    if_name: &str,
    vpn_ip: Ipv4Addr,
    prefix_len: u8,
) -> Result<Arc<AsyncDevice>, Box<dyn Error>> {
    let dev = DeviceBuilder::new()
        .name(if_name)
        .ipv4(vpn_ip, prefix_len, None)
        .mtu(TUN_MTU)
        .build_async()
        .map_err(|e| {
            format!(
                "Khong tao duoc card mang ao TUN '{if_name}' ({e}). Hay kiem tra quyen Admin/root va driver Wintun/tun!"
            )
        })?;

    println!(
        "[TUN UP] Giao dien='{}' | IPv4={vpn_ip}/{prefix_len} | MTU={TUN_MTU}",
        dev.name().unwrap_or_else(|_| if_name.to_string())
    );
    Ok(Arc::new(dev))
}

// Gửi/nhận khung bắt tay Noise XX qua kênh TCP control ban đầu
async fn write_hs_frame(stream: &mut TcpStream, data: &[u8]) -> Result<(), Box<dyn Error>> {
    stream.write_u16(data.len() as u16).await?;
    stream.write_all(data).await?;
    stream.flush().await?;
    Ok(())
}

async fn read_hs_frame(stream: &mut TcpStream) -> Result<Vec<u8>, Box<dyn Error>> {
    let len = stream.read_u16().await? as usize;
    let mut buf = vec![0u8; len];
    stream.read_exact(&mut buf).await?;
    Ok(buf)
}

// =========================================================================
// 2. VÒNG LẶP ĐƯỜNG HẦM VPN HAI CHIỀU: TUN <-> NOISE <-> UDP
// =========================================================================
async fn run_vpn_tunnel(
    tun: Arc<AsyncDevice>,
    udp: Arc<UdpSocket>,
    peer_udp: Arc<RwLock<Option<SocketAddr>>>,
    transport: TransportState,
) -> Result<(), Box<dyn Error>> {
    let cipher_state = Arc::new(Mutex::new(transport));

    // Chiều 1 (Outbound): Đọc gói IP thô từ TUN -> mã hóa Noise -> gửi qua UDP tới peer
    let tun_tx = Arc::clone(&tun);
    let udp_tx = Arc::clone(&udp);
    let peer_tx = Arc::clone(&peer_udp);
    let state_tx = Arc::clone(&cipher_state);

    let outbound_task = tokio::spawn(async move {
        let mut ip_buf = vec![0u8; MAX_PKT_LEN];
        let mut enc_buf = vec![0u8; MAX_PKT_LEN];

        loop {
            let Ok(n) = tun_tx.recv(&mut ip_buf).await else {
                break;
            };
            if n == 0 {
                continue;
            }

            let target = { *peer_tx.read().await };
            let Some(dest) = target else {
                // Chưa biết địa chỉ UDP của peer (trường hợp Server chờ gói đầu tiên từ Client)
                continue;
            };

            let enc_len = {
                let mut tr = state_tx.lock().await;
                match tr.write_message(&ip_buf[..n], &mut enc_buf) {
                    Ok(len) => len,
                    Err(e) => {
                        eprintln!("[ENC ERR] Loi ma hoa goi IP ({n} B): {e}");
                        continue;
                    }
                }
            };

            let _ = udp_tx.send_to(&enc_buf[..enc_len], dest).await;
        }
    });

    // Chiều 2 (Inbound): Nhận gói UDP đã mã hóa -> giải mã Noise -> ghi gói IP thô vào TUN
    let tun_rx = Arc::clone(&tun);
    let udp_rx = Arc::clone(&udp);
    let peer_rx = Arc::clone(&peer_udp);
    let state_rx = Arc::clone(&cipher_state);

    let inbound_task = tokio::spawn(async move {
        let mut udp_buf = vec![0u8; MAX_PKT_LEN];
        let mut dec_buf = vec![0u8; MAX_PKT_LEN];

        loop {
            let Ok((n, src_addr)) = udp_rx.recv_from(&mut udp_buf).await else {
                break;
            };

            // Học/cập nhật địa chỉ UDP nguồn của peer mỗi khi nhận gói hợp lệ
            {
                let mut w = peer_rx.write().await;
                if *w != Some(src_addr) {
                    *w = Some(src_addr);
                    println!("[UDP ENDPOINT] Cap nhat dia chi UDP peer -> {src_addr}");
                }
            }

            let dec_len = {
                let mut tr = state_rx.lock().await;
                match tr.read_message(&udp_buf[..n], &mut dec_buf) {
                    Ok(len) => len,
                    Err(e) => {
                        eprintln!("[DEC ERR] Tu choi goi UDP tu {src_addr}: {e}");
                        continue;
                    }
                }
            };

            let _ = tun_rx.send(&dec_buf[..dec_len]).await;
        }
    });

    println!("[VPN ACTIVE] Duong ham TUN <-> Noise XX <-> UDP da san sang!\n");
    let _ = tokio::join!(outbound_task, inbound_task);
    Ok(())
}

// =========================================================================
// 3. CHẾ ĐỘ SERVER (Responder TUN 10.200.0.1/24) & CLIENT (Initiator TUN 10.200.0.2/24)
// =========================================================================
async fn run_server(ctrl_addr: SocketAddr, udp_bind: SocketAddr) -> Result<(), Box<dyn Error>> {
    let tun = create_tun_device("tun-vpn-srv", Ipv4Addr::new(10, 200, 0, 1), 24).await?;
    let udp = Arc::new(UdpSocket::bind(udp_bind).await?);
    println!("[VPN SERVER] Cho bat tay TCP tai {ctrl_addr} | UDP tunnel tai {udp_bind}");

    let listener = TcpListener::bind(ctrl_addr).await?;
    let (mut stream, peer) = listener.accept().await?;
    println!("[HANDSHAKE] Ket noi dieu khien tu {peer} -> bat tay Noise XX...");

    let builder = Builder::new(NOISE_PATTERN.parse()?);
    let keypair = builder.generate_keypair()?;
    let mut hs = builder
        .local_private_key(&keypair.private)
        .build_responder()?;

    let mut buf = vec![0u8; MAX_PKT_LEN];
    let m1 = read_hs_frame(&mut stream).await?;
    hs.read_message(&m1, &mut buf)?;

    let len2 = hs.write_message(&[], &mut buf)?;
    write_hs_frame(&mut stream, &buf[..len2]).await?;

    let m3 = read_hs_frame(&mut stream).await?;
    hs.read_message(&m3, &mut buf)?;

    let transport = hs.into_transport_mode()?;
    drop(stream); // Đóng kênh TCP handshake; lưu lượng IP từ đây đi hoàn toàn qua UDP
    println!("[HANDSHAKE OK] Hoan tat Noise XX tren Server.");

    let peer_udp = Arc::new(RwLock::new(None));
    run_vpn_tunnel(tun, udp, peer_udp, transport).await
}

async fn run_client(
    server_ctrl: SocketAddr,
    server_udp: SocketAddr,
) -> Result<(), Box<dyn Error>> {
    let tun = create_tun_device("tun-vpn-cli", Ipv4Addr::new(10, 200, 0, 2), 24).await?;
    let udp = Arc::new(UdpSocket::bind("0.0.0.0:0").await?);
    println!("[VPN CLIENT] Ket noi handshake toi {server_ctrl} -> UDP peer {server_udp}");

    let mut stream = TcpStream::connect(server_ctrl).await?;
    let builder = Builder::new(NOISE_PATTERN.parse()?);
    let keypair = builder.generate_keypair()?;
    let mut hs = builder
        .local_private_key(&keypair.private)
        .build_initiator()?;

    let mut buf = vec![0u8; MAX_PKT_LEN];
    let len1 = hs.write_message(&[], &mut buf)?;
    write_hs_frame(&mut stream, &buf[..len1]).await?;

    let m2 = read_hs_frame(&mut stream).await?;
    hs.read_message(&m2, &mut buf)?;

    let len3 = hs.write_message(&[], &mut buf)?;
    write_hs_frame(&mut stream, &buf[..len3]).await?;

    let transport = hs.into_transport_mode()?;
    drop(stream);
    println!("[HANDSHAKE OK] Hoan tat Noise XX tren Client.");

    // Gửi 1 gói probe UDP rỗng đã mã hóa để Server học ngay UDP endpoint của Client
    let mut init_transport = transport;
    let probe_len = init_transport.write_message(b"VPN_KEEPALIVE", &mut buf)?;
    udp.send_to(&buf[..probe_len], server_udp).await?;

    let peer_udp = Arc::new(RwLock::new(Some(server_udp)));
    run_vpn_tunnel(tun, udp, peer_udp, init_transport).await
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = env::args().skip(1).collect();
    let mode = args.first().map(String::as_str).unwrap_or("help");

    match mode {
        "server" => {
            let ctrl: SocketAddr = args
                .get(1)
                .map(String::as_str)
                .unwrap_or("127.0.0.1:7100")
                .parse()?;
            let udp_bind: SocketAddr = args
                .get(2)
                .map(String::as_str)
                .unwrap_or("127.0.0.1:7101")
                .parse()?;
            run_server(ctrl, udp_bind).await?;
        }
        "client" => {
            let ctrl: SocketAddr = args
                .get(1)
                .map(String::as_str)
                .unwrap_or("127.0.0.1:7100")
                .parse()?;
            let udp_peer: SocketAddr = args
                .get(2)
                .map(String::as_str)
                .unwrap_or("127.0.0.1:7101")
                .parse()?;
            run_client(ctrl, udp_peer).await?;
        }
        _ => {
            println!("Cach dung (can quyen Administrator / sudo):");
            println!("  1) VPN Server : cargo run -- server [127.0.0.1:7100] [127.0.0.1:7101]");
            println!("  2) VPN Client : cargo run -- client [127.0.0.1:7100] [127.0.0.1:7101]");
        }
    }

    Ok(())
}


// 4. Chạy và kiểm tra
// Terminal 1 (Chạy với quyền Admin/sudo):
// cargo run -- server
// Terminal 2 (Chạy với quyền Admin/sudo):
// cargo run -- client
// Sau khi cả 2 báo [VPN ACTIVE], thử gửi ping qua địa chỉ IP ảo trong dải 10.200.0.0/24:
// ping 10.200.0.1

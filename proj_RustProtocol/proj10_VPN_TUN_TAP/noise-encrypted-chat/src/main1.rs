use snow::{Builder, TransportState};
use std::env;
use std::error::Error;
use std::net::SocketAddr;
use std::sync::Arc;
use tokio::io::{self, AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

const NOISE_PATTERN: &str = "Noise_XX_25519_ChaChaPoly_BLAKE2s";
const MAX_FRAME_LEN: usize = 65_535;

async fn write_frame(stream: &mut TcpStream, payload: &[u8]) -> Result<(), Box<dyn Error>> {
    if payload.len() > MAX_FRAME_LEN {
        return Err("Khung Noise vuot qua 65535 byte".into());
    }
    stream.write_u16(payload.len() as u16).await?;
    stream.write_all(payload).await?;
    stream.flush().await?;
    Ok(())
}

async fn read_frame(stream: &mut TcpStream) -> Result<Vec<u8>, Box<dyn Error>> {
    let len = stream.read_u16().await? as usize;
    let mut buf = vec![0u8; len];
    stream.read_exact(&mut buf).await?;
    Ok(buf)
}

// =========================================================================
// 1. RESPONDER (SERVER)
// =========================================================================
async fn run_responder(bind_addr: SocketAddr) -> Result<(), Box<dyn Error>> {
    let listener = TcpListener::bind(bind_addr).await?;
    println!("[NOISE SERVER] Dang lang nghe tai {bind_addr} ({NOISE_PATTERN})\n");

    let (mut stream, peer) = listener.accept().await?;
    println!("[NOISE SERVER] Ket noi tu {peer} -> bat dau bat tay Noise XX...");

    let builder = Builder::new(NOISE_PATTERN.parse()?);
    let static_key = builder.generate_keypair()?;
    let mut handshake = builder
        .local_private_key(&static_key.private) // Bỏ `?` vì local_private_key trả về Builder
        .build_responder()?;

    let mut msg_buf = vec![0u8; MAX_FRAME_LEN];

    let pkt1 = read_frame(&mut stream).await?;
    handshake.read_message(&pkt1, &mut msg_buf)?;

    let len2 = handshake.write_message(&[], &mut msg_buf)?;
    write_frame(&mut stream, &msg_buf[..len2]).await?;

    let pkt3 = read_frame(&mut stream).await?;
    handshake.read_message(&pkt3, &mut msg_buf)?;

    let transport = handshake.into_transport_mode()?;
    let peer_key_hex: String = transport
        .get_remote_static()
        .map(|k| k.iter().map(|b| format!("{b:02x}")).collect())
        .unwrap_or_else(|| "none".to_string());
    println!("[NOISE OK] Bat tay hoan tat! Client Static Key: {peer_key_hex}\n");

    run_chat_session(stream, transport, "PEER").await
}

// =========================================================================
// 2. INITIATOR (CLIENT)
// =========================================================================
async fn run_initiator(server_addr: SocketAddr) -> Result<(), Box<dyn Error>> {
    println!("[NOISE CLIENT] Dang ket noi toi {server_addr}...");
    let mut stream = TcpStream::connect(server_addr).await?;

    let builder = Builder::new(NOISE_PATTERN.parse()?);
    let static_key = builder.generate_keypair()?;
    let mut handshake = builder
        .local_private_key(&static_key.private) // Bỏ `?` vì local_private_key trả về Builder
        .build_initiator()?;

    let mut msg_buf = vec![0u8; MAX_FRAME_LEN];

    let len1 = handshake.write_message(&[], &mut msg_buf)?;
    write_frame(&mut stream, &msg_buf[..len1]).await?;

    let pkt2 = read_frame(&mut stream).await?;
    handshake.read_message(&pkt2, &mut msg_buf)?;

    let len3 = handshake.write_message(&[], &mut msg_buf)?;
    write_frame(&mut stream, &msg_buf[..len3]).await?;

    let transport = handshake.into_transport_mode()?;
    let peer_key_hex: String = transport
        .get_remote_static()
        .map(|k| k.iter().map(|b| format!("{b:02x}")).collect())
        .unwrap_or_else(|| "none".to_string());
    println!("[NOISE OK] Bat tay hoan tat! Server Static Key: {peer_key_hex}\n");

    run_chat_session(stream, transport, "SERVER").await
}

async fn run_chat_session(
    stream: TcpStream,
    transport: TransportState,
    remote_label: &str,
) -> Result<(), Box<dyn Error>> {
    let transport = Arc::new(tokio::sync::Mutex::new(transport));
    let (mut read_half, mut write_half) = stream.into_split();

    let recv_transport = Arc::clone(&transport);
    let label = remote_label.to_string();

    let reader_task = tokio::spawn(async move {
        let mut cipher_buf = vec![0u8; MAX_FRAME_LEN];
        let mut plain_buf = vec![0u8; MAX_FRAME_LEN];

        loop {
            let Ok(len) = read_half.read_u16().await else {
                println!("\n[{label}] Da ngat ket noi.");
                break;
            };
            let len = len as usize;
            if len > cipher_buf.len() || read_half.read_exact(&mut cipher_buf[..len]).await.is_err() {
                break;
            }

            let mut tr = recv_transport.lock().await;
            match tr.read_message(&cipher_buf[..len], &mut plain_buf) {
                Ok(n) => {
                    let msg = String::from_utf8_lossy(&plain_buf[..n]);
                    println!("[ENCRYPTED <- {label}] {msg}");
                }
                Err(e) => {
                    eprintln!("[DECRYPT ERR] Goi tin bi gia mao hoac sai khoa: {e}");
                    break;
                }
            }
        }
    });

    let mut stdin = BufReader::new(io::stdin()).lines();
    let mut out_buf = vec![0u8; MAX_FRAME_LEN];
    println!("Nhap tin nhan va nhan Enter (go /quit de thoat):");

    while let Ok(Some(line)) = stdin.next_line().await {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed == "/quit" {
            break;
        }

        let cipher_len = {
            let mut tr = transport.lock().await;
            tr.write_message(trimmed.as_bytes(), &mut out_buf)?
        };

        write_half.write_u16(cipher_len as u16).await?;
        write_half.write_all(&out_buf[..cipher_len]).await?;
        write_half.flush().await?;
    }

    reader_task.abort();
    Ok(())
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = env::args().skip(1).collect();
    let mode = args.first().map(String::as_str).unwrap_or("help");
    let addr: SocketAddr = args
        .get(1)
        .map(String::as_str)
        .unwrap_or("127.0.0.1:7001")
        .parse()?;

    match mode {
        "server" => run_responder(addr).await?,
        "client" => run_initiator(addr).await?,
        _ => {
            println!("Cach dung:");
            println!("  1) Noise Server (Responder) : cargo run -- server [127.0.0.1:7001]");
            println!("  2) Noise Client (Initiator) : cargo run -- client [127.0.0.1:7001]");
        }
    }
    Ok(())
}


// 4. Chạy và kiểm tra trên 2 cửa sổ PowerShell
// Terminal 1 (Khởi động Noise Server / Responder):
// cargo run -- server
// Terminal 2 (Khởi động Noise Client / Initiator):
// cargo run -- client
// Sau khi cả 2 cửa sổ in [NOISE OK] Bat tay hoan tat! kèm Static Public Key hex, gõ tin nhắn ở bất kỳ cửa sổ nào để gửi/nhận qua kênh đã mã hóa Noise XX

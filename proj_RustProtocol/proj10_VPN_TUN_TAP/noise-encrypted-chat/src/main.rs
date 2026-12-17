// Sang Bước 2 (bước cuối của noise-encrypted-chat): bổ sung Static Public Key Pinning (kiểm tra khóa tĩnh X25519 của peer sau khi bắt tay Noise XX để chống MITM) và lệnh /rekey xoay khóa phiên (rekey_outgoing / rekey_incoming) ngay trên kênh đang chạy.

use snow::{Builder, TransportState};
use std::env;
use std::error::Error;
use std::net::SocketAddr;
use std::sync::Arc;
use tokio::io::{self, AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

const NOISE_PATTERN: &str = "Noise_XX_25519_ChaChaPoly_BLAKE2s";
const MAX_FRAME_LEN: usize = 65_535;
const KIND_DATA: u8 = 0x01;  // [M] Khung tin nhắn dữ liệu đã mã hóa
const KIND_REKEY: u8 = 0x02; // [M] Khung báo hiệu xoay khóa phiên (rekey)

async fn write_handshake_frame(stream: &mut TcpStream, payload: &[u8]) -> Result<(), Box<dyn Error>> {
    if payload.len() > MAX_FRAME_LEN {
        return Err("Khung Noise vuot qua 65535 byte".into());
    }
    stream.write_u16(payload.len() as u16).await?;
    stream.write_all(payload).await?;
    stream.flush().await?;
    Ok(())
}

async fn read_handshake_frame(stream: &mut TcpStream) -> Result<Vec<u8>, Box<dyn Error>> {
    let len = stream.read_u16().await? as usize;
    let mut buf = vec![0u8; len];
    stream.read_exact(&mut buf).await?;
    Ok(buf)
}

// [M] Ghi khung Transport: [total_len: u16 BE][kind: u8][ciphertext]
async fn write_transport_frame(
    write_half: &mut tokio::net::tcp::WriteHalf<'_>,
    kind: u8,
    cipher: &[u8],
) -> Result<(), Box<dyn Error>> {
    let total_len = 1 + cipher.len();
    if total_len > MAX_FRAME_LEN {
        return Err("Khung transport vuot qua 65535 byte".into());
    }
    write_half.write_u16(total_len as u16).await?;
    write_half.write_u8(kind).await?;
    write_half.write_all(cipher).await?;
    write_half.flush().await?;
    Ok(())
}

// [M] Kiểm tra và in Static Public Key của peer sau khi hoàn tất bắt tay Noise XX
fn verify_peer_key(
    transport: &TransportState,
    pinned_hex: Option<&str>,
) -> Result<String, Box<dyn Error>> {
    let peer_key_hex: String = transport
        .get_remote_static()
        .map(|k: &[u8]| k.iter().map(|b| format!("{b:02x}")).collect())
        .unwrap_or_else(|| "none".to_string());

    if let Some(expected) = pinned_hex {
        let norm_expected = expected.trim().to_ascii_lowercase();
        if peer_key_hex != norm_expected {
            return Err(format!(
                "PIN MISMATCH! Khoa peer ({peer_key_hex}) khong khop khoa da pin ({norm_expected})"
            )
            .into());
        }
        println!("[KEY PIN OK] Khoa cong khai peer khop voi khoa da pin.");
    } else {
        println!("[KEY PIN HINT] Chua pin khoa. Co the pin khoa nay o lan chay sau:");
        println!("               {peer_key_hex}");
    }

    Ok(peer_key_hex)
}

// =========================================================================
// 1. RESPONDER (SERVER)
// =========================================================================
async fn run_responder(
    bind_addr: SocketAddr,
    pinned_hex: Option<String>,
) -> Result<(), Box<dyn Error>> {
    let listener = TcpListener::bind(bind_addr).await?;
    println!("[NOISE SERVER] Dang lang nghe tai {bind_addr} ({NOISE_PATTERN})\n");

    let (mut stream, peer) = listener.accept().await?;
    println!("[NOISE SERVER] Ket noi tu {peer} -> bat dau bat tay Noise XX...");

    let builder = Builder::new(NOISE_PATTERN.parse()?);
    let static_key = builder.generate_keypair()?;
    let mut handshake = builder
        .local_private_key(&static_key.private)
        .build_responder()?;

    let mut msg_buf = vec![0u8; MAX_FRAME_LEN];

    let pkt1 = read_handshake_frame(&mut stream).await?;
    handshake.read_message(&pkt1, &mut msg_buf)?;

    let len2 = handshake.write_message(&[], &mut msg_buf)?;
    write_handshake_frame(&mut stream, &msg_buf[..len2]).await?;

    let pkt3 = read_handshake_frame(&mut stream).await?;
    handshake.read_message(&pkt3, &mut msg_buf)?;

    let transport = handshake.into_transport_mode()?;
    let peer_key_hex = verify_peer_key(&transport, pinned_hex.as_deref())?;
    println!("[NOISE OK] Bat tay hoan tat! Client Static Key: {peer_key_hex}\n");

    run_chat_session(stream, transport, "PEER").await
}

// =========================================================================
// 2. INITIATOR (CLIENT)
// =========================================================================
async fn run_initiator(
    server_addr: SocketAddr,
    pinned_hex: Option<String>,
) -> Result<(), Box<dyn Error>> {
    println!("[NOISE CLIENT] Dang ket noi toi {server_addr}...");
    let mut stream = TcpStream::connect(server_addr).await?;

    let builder = Builder::new(NOISE_PATTERN.parse()?);
    let static_key = builder.generate_keypair()?;
    let mut handshake = builder
        .local_private_key(&static_key.private)
        .build_initiator()?;

    let mut msg_buf = vec![0u8; MAX_FRAME_LEN];

    let len1 = handshake.write_message(&[], &mut msg_buf)?;
    write_handshake_frame(&mut stream, &msg_buf[..len1]).await?;

    let pkt2 = read_handshake_frame(&mut stream).await?;
    handshake.read_message(&pkt2, &mut msg_buf)?;

    let len3 = handshake.write_message(&[], &mut msg_buf)?;
    write_handshake_frame(&mut stream, &msg_buf[..len3]).await?;

    let transport = handshake.into_transport_mode()?;
    let peer_key_hex = verify_peer_key(&transport, pinned_hex.as_deref())?;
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
            let Ok(total_len) = read_half.read_u16().await else {
                println!("\n[{label}] Da ngat ket noi.");
                break;
            };
            let total_len = total_len as usize;
            if total_len < 1 || total_len - 1 > cipher_buf.len() {
                break;
            }
            let Ok(kind) = read_half.read_u8().await else {
                break;
            };
            let body_len = total_len - 1;
            if read_half.read_exact(&mut cipher_buf[..body_len]).await.is_err() {
                break;
            }

            let mut tr = recv_transport.lock().await;
            if kind == KIND_REKEY {
                // [M] Đồng bộ xoay khóa chiều nhận (ingress) khi peer báo hiệu rekey
                tr.rekey_incoming();
                let _ = tr.read_message(&cipher_buf[..body_len], &mut plain_buf);
                println!("[REKEY IN <- {label}] Peer da xoay khoa -> da cap nhat incoming cipher key.");
                continue;
            }

            match tr.read_message(&cipher_buf[..body_len], &mut plain_buf) {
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
    println!("Lenh: /rekey (xoay khoa phien), /quit (thoat), hoac go tin nhan bat ky:");

    while let Ok(Some(line)) = stdin.next_line().await {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed == "/quit" {
            break;
        }

        if trimmed == "/rekey" {
            // [M] Xoay khóa chiều gửi (egress) và gửi khung KIND_REKEY để peer xoay khóa chiều nhận
            let cipher_len = {
                let mut tr = transport.lock().await;
                tr.rekey_outgoing();
                tr.write_message(b"rekey", &mut out_buf)?
            };
            write_transport_frame(&mut write_half, KIND_REKEY, &out_buf[..cipher_len]).await?;
            println!("[REKEY OUT] Da xoay khoa gui (outgoing cipher key rotated).");
            continue;
        }

        let cipher_len = {
            let mut tr = transport.lock().await;
            tr.write_message(trimmed.as_bytes(), &mut out_buf)?
        };

        write_transport_frame(&mut write_half, KIND_DATA, &out_buf[..cipher_len]).await?;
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

    // [M] Hỗ trợ tùy chọn --pin <hex_key> ở cuối dòng lệnh
    let mut pinned_hex = None;
    let mut i = 2;
    while i < args.len() {
        if args[i] == "--pin" {
            if let Some(hex) = args.get(i + 1) {
                pinned_hex = Some(hex.clone());
                i += 2;
                continue;
            }
        }
        i += 1;
    }

    match mode {
        "server" => run_responder(addr, pinned_hex).await?,
        "client" => run_initiator(addr, pinned_hex).await?,
        _ => {
            println!("Cach dung:");
            println!("  1) Noise Server : cargo run -- server [127.0.0.1:7001] [--pin <hex_key>]");
            println!("  2) Noise Client : cargo run -- client [127.0.0.1:7001] [--pin <hex_key>]");
        }
    }
    Ok(())
}

// 2. Chạy và kiểm chứng /rekey và --pin
// Khởi động server và client như Bước 1, sau khi bắt tay xong gõ /rekey ở một bên rồi tiếp tục gửi tin nhắn — cả hai phía vẫn giải mã bình thường với bộ khóa phiên mới.
// Copy chuỗi hex khóa công khai được in ra sau khi bắt tay, thử chạy lại kèm --pin <hex_key> để xác nhận [KEY PIN OK], hoặc thử --pin sai 1 ký tự để thấy chương trình từ chối kết nối ngay (PIN MISMATCH!).

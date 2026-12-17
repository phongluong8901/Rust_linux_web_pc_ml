// Sang Bước 2 (bước cuối của webrtc-datachannel-peer & Nhóm 8): cấu hình DataChannel sang chế độ Unordered / Unreliable (ordered: false, max_retransmits: 0 — tắt truyền lại để đạt độ trễ cực thấp như điều khiển robot/game), bổ sung giao thức Binary Frame và lệnh /ping đo RTT thực tế theo thời gian thực cùng /bin <bytes> bắn gói nhị phân.

use bytes::{BufMut, Bytes, BytesMut}; // [M] Đóng gói khung nhị phân (PING / PONG / BINARY)
use std::env;
use std::error::Error;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH}; // [M] Lấy mốc thời gian micro-giây để đo RTT Ping-Pong
use tokio::io::{self, AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Notify;
use webrtc::api::APIBuilder;
use webrtc::data_channel::data_channel_init::RTCDataChannelInit; // [M] Cấu hình Unordered / Unreliable
use webrtc::data_channel::data_channel_message::DataChannelMessage;
use webrtc::data_channel::RTCDataChannel;
use webrtc::ice_transport::ice_server::RTCIceServer;
use webrtc::peer_connection::configuration::RTCConfiguration;
use webrtc::peer_connection::peer_connection_state::RTCPeerConnectionState;
use webrtc::peer_connection::sdp::session_description::RTCSessionDescription;
use webrtc::peer_connection::RTCPeerConnection;

// [M] Mã loại khung nhị phân (Byte 0 của payload Binary)
const FRAME_PING: u8 = 0x01; // [M] [0x01][seq: u32 BE][sent_us: u64 BE]
const FRAME_PONG: u8 = 0x02; // [M] [0x02][seq: u32 BE][sent_us: u64 BE]
const FRAME_DATA: u8 = 0x03; // [M] [0x03][raw binary payload...]

// [M] Lấy thời gian hiện tại theo micro-giây (u64) để tính RTT chính xác
fn now_micros() -> u64 { // [M]
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_micros() as u64
}

async fn create_peer_connection() -> Result<Arc<RTCPeerConnection>, Box<dyn Error>> {
    let api = APIBuilder::new().build();
    let config = RTCConfiguration {
        ice_servers: vec![RTCIceServer {
            urls: vec!["stun:stun.l.google.com:19302".to_owned()],
            ..Default::default()
        }],
        ..Default::default()
    };

    let pc = Arc::new(api.new_peer_connection(config).await?);

    pc.on_peer_connection_state_change(Box::new(move |state: RTCPeerConnectionState| {
        println!("[ICE/DTLS STATE] Trang thai ket noi P2P: {state}");
        Box::pin(async {})
    }));

    Ok(pc)
}

// [M] Gắn handler hỗ trợ cả Text Chat lẫn Binary Frame (tự động trả PONG khi nhận PING)
fn attach_channel_handlers(dc: &Arc<RTCDataChannel>, opened: Arc<Notify>) {
    let label = dc.label().to_owned();
    let open_label = label.clone();

    dc.on_open(Box::new(move || {
        println!("[DATACHANNEL] Kenh '{open_label}' DA MO (Unordered, MaxRetransmits=0)!");
        println!("Cac lenh ho tro:");
        println!("  - Go text bat ky : Chat P2P");
        println!("  - /ping [so_goi] : Do do tre RTT P2P bang Binary PING/PONG");
        println!("  - /bin <bytes>   : Gui goi nhi phan (vd: /bin 1024)");
        println!("  - /quit          : Dong ket noi\n");
        opened.notify_one();
        Box::pin(async {})
    }));

    let dc_reply = Arc::clone(dc); // [M] Clone Arc để gửi PONG ngược lại ngay trong on_message
    dc.on_message(Box::new(move |msg: DataChannelMessage| {
        let dc_inner = Arc::clone(&dc_reply);
        let label_inner = label.clone();
        Box::pin(async move {
            // 1. Nhánh tin nhắn văn bản thông thường
            if msg.is_string {
                let text = String::from_utf8_lossy(&msg.data);
                println!("[TEXT <- {label_inner}] {text}");
                return;
            }

            // 2. [M] Nhánh dữ liệu nhị phân (Binary Frame)
            let data = &msg.data;
            if data.is_empty() {
                return;
            }
            match data[0] {
                FRAME_PING if data.len() >= 13 => {
                    // Đổi byte đầu 0x01 -> 0x02 và phản hồi ngay lập tức
                    let mut pong = BytesMut::with_capacity(data.len());
                    pong.put_u8(FRAME_PONG);
                    pong.put_slice(&data[1..]);
                    let _ = dc_inner.send(&pong.freeze()).await;
                }
                FRAME_PONG if data.len() >= 13 => {
                    let seq = u32::from_be_bytes([data[1], data[2], data[3], data[4]]);
                    let sent_us = u64::from_be_bytes([
                        data[5], data[6], data[7], data[8], data[9], data[10], data[11], data[12],
                    ]);
                    let rtt_ms = (now_micros().saturating_sub(sent_us)) as f64 / 1000.0;
                    println!("[PONG <- {label_inner}] seq={seq} | RTT = {rtt_ms:.3} ms");
                }
                FRAME_DATA => {
                    let payload = &data[1..];
                    let checksum: u32 = payload.iter().map(|&b| b as u32).sum();
                    println!(
                        "[BIN  <- {label_inner}] Nhan {} byte nhi phan | sum={checksum}",
                        payload.len()
                    );
                }
                other => {
                    println!("[BIN  <- {label_inner}] Frame la 0x{other:02X} ({} byte)", data.len());
                }
            }
        })
    }));
}

async fn chat_loop(dc: Arc<RTCDataChannel>) -> Result<(), Box<dyn Error>> {
    let mut stdin = BufReader::new(io::stdin()).lines();
    let mut ping_seq: u32 = 1; // [M]

    while let Ok(Some(line)) = stdin.next_line().await {
        let text = line.trim();
        if text.is_empty() {
            continue;
        }
        if text == "/quit" {
            break;
        }

        // [M] Lệnh /ping [n]: gửi n gói Binary PING cách nhau 200ms để đo RTT
        if text == "/ping" || text.starts_with("/ping ") {
            let count: u32 = text
                .split_whitespace()
                .nth(1)
                .and_then(|s| s.parse().ok())
                .unwrap_or(5);
            for _ in 0..count {
                let mut pkt = BytesMut::with_capacity(13);
                pkt.put_u8(FRAME_PING);
                pkt.put_u32(ping_seq);
                pkt.put_u64(now_micros());
                dc.send(&pkt.freeze()).await?;
                ping_seq = ping_seq.wrapping_add(1);
                tokio::time::sleep(std::time::Duration::from_millis(200)).await;
            }
        } else if let Some(size_str) = text.strip_prefix("/bin ") {
            // [M] Lệnh /bin <size>: gửi gói dữ liệu nhị phân kích thước tùy chọn
            let size: usize = size_str.trim().parse().unwrap_or(1024).min(65_000);
            let mut pkt = BytesMut::with_capacity(1 + size);
            pkt.put_u8(FRAME_DATA);
            for i in 0..size {
                pkt.put_u8((i & 0xFF) as u8);
            }
            let bytes: Bytes = pkt.freeze();
            dc.send(&bytes).await?;
            println!("[ME -> BIN] Da gui {size} byte nhi phan qua DataChannel.");
        } else {
            dc.send_text(text.to_string()).await?;
            println!("[ME -> TEXT] {text}");
        }
    }
    Ok(())
}

// =========================================================================
// 1. PEER A (OFFER)
// =========================================================================
async fn run_offer(signal_addr: SocketAddr) -> Result<(), Box<dyn Error>> {
    let pc = create_peer_connection().await?;
    let opened = Arc::new(Notify::new());

    // [M] Cấu hình DataChannel độ trễ cực thấp: không ép thứ tự & không truyền lại gói mất (giống UDP)
    let dc_init = RTCDataChannelInit {
        ordered: Some(false),
        max_retransmits: Some(0),
        ..Default::default()
    };
    let dc = pc.create_data_channel("rust-p2p-lowlatency", Some(dc_init)).await?; // [M]
    attach_channel_handlers(&dc, Arc::clone(&opened));

    let offer = pc.create_offer(None).await?;
    let mut gather_complete = pc.gathering_complete_promise().await;
    pc.set_local_description(offer).await?;
    println!("[PEER A] Dang gom ICE/STUN candidates...");
    let _ = gather_complete.recv().await;

    let local_sdp = pc
        .local_description()
        .await
        .ok_or("Khong lay duoc Local SDP")?;
    let offer_json = serde_json::to_string(&local_sdp)?;

    let listener = TcpListener::bind(signal_addr).await?;
    println!("[PEER A] Da san sang! Dang cho Peer B ket noi Signaling tai {signal_addr}...");
    let (mut sock, peer) = listener.accept().await?;
    println!("[SIGNALING] Peer B ({peer}) da ket noi -> dang trao doi SDP...");

    sock.write_u32(offer_json.len() as u32).await?;
    sock.write_all(offer_json.as_bytes()).await?;
    sock.flush().await?;

    let ans_len = sock.read_u32().await? as usize;
    let mut ans_buf = vec![0u8; ans_len];
    sock.read_exact(&mut ans_buf).await?;
    drop(sock);

    let answer: RTCSessionDescription = serde_json::from_slice(&ans_buf)?;
    pc.set_remote_description(answer).await?;
    println!("[PEER A] Da nap Remote SDP Answer! Dang cho thiet lap kenh DTLS/SCTP...");

    opened.notified().await;
    chat_loop(dc).await?;
    pc.close().await?;
    Ok(())
}

// =========================================================================
// 2. PEER B (ANSWER)
// =========================================================================
async fn run_answer(signal_addr: SocketAddr) -> Result<(), Box<dyn Error>> {
    let pc = create_peer_connection().await?;
    let opened = Arc::new(Notify::new());
    let (dc_tx, dc_rx) = tokio::sync::oneshot::channel::<Arc<RTCDataChannel>>();
    let dc_tx = Arc::new(tokio::sync::Mutex::new(Some(dc_tx)));

    let opened_ref = Arc::clone(&opened);
    pc.on_data_channel(Box::new(move |dc: Arc<RTCDataChannel>| {
        let opened_inner = Arc::clone(&opened_ref);
        let tx_ref = Arc::clone(&dc_tx);
        Box::pin(async move {
            attach_channel_handlers(&dc, opened_inner);
            if let Some(tx) = tx_ref.lock().await.take() {
                let _ = tx.send(dc);
            }
        })
    }));

    println!("[PEER B] Dang ket noi Signaling toi {signal_addr}...");
    let mut sock = TcpStream::connect(signal_addr).await?;
    let offer_len = sock.read_u32().await? as usize;
    let mut offer_buf = vec![0u8; offer_len];
    sock.read_exact(&mut offer_buf).await?;

    let offer: RTCSessionDescription = serde_json::from_slice(&offer_buf)?;
    pc.set_remote_description(offer).await?;

    let answer = pc.create_answer(None).await?;
    let mut gather_complete = pc.gathering_complete_promise().await;
    pc.set_local_description(answer).await?;
    println!("[PEER B] Dang gom ICE/STUN candidates...");
    let _ = gather_complete.recv().await;

    let local_sdp = pc
        .local_description()
        .await
        .ok_or("Khong lay duoc Local SDP Answer")?;
    let answer_json = serde_json::to_string(&local_sdp)?;

    sock.write_u32(answer_json.len() as u32).await?;
    sock.write_all(answer_json.as_bytes()).await?;
    sock.flush().await?;
    drop(sock);

    println!("[PEER B] Da gui SDP Answer! Dang cho kenh DataChannel mo...");
    let dc = dc_rx.await?;
    opened.notified().await;
    chat_loop(dc).await?;
    pc.close().await?;
    Ok(())
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = env::args().skip(1).collect();
    let mode = args.first().map(String::as_str).unwrap_or("help");
    let signal_addr: SocketAddr = args
        .get(1)
        .map(String::as_str)
        .unwrap_or("127.0.0.1:9000")
        .parse()?;

    match mode {
        "offer" => run_offer(signal_addr).await?,
        "answer" => run_answer(signal_addr).await?,
        _ => {
            println!("Cach dung:");
            println!("  1) Peer A (Offer)  : cargo run -- offer [127.0.0.1:9000]");
            println!("  2) Peer B (Answer) : cargo run -- answer [127.0.0.1:9000]");
        }
    }
    Ok(())
}

// 3. Chạy và kiểm chứng Binary Frame + RTT
// Terminal 1 (Peer A): cargo run -- offer
// Terminal 2 (Peer B): cargo run -- answer
// Khi DataChannel báo đã mở, gõ thử trên bất kỳ cửa sổ nào:
// /ping 5
// /bin 4096
// (Bạn sẽ thấy [PONG] seq=1..5 | RTT = 0.xxx ms và [BIN] Nhan 4096 byte nhi phan chạy trực tiếp qua DTLS/SCTP UDP.)

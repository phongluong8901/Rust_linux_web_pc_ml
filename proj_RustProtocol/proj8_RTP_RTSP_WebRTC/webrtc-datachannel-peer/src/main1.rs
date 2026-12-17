use std::env; // Đọc tham số dòng lệnh (offer / answer)
use std::error::Error; // Kiểu lỗi tổng quát Box<dyn Error>
use std::net::SocketAddr; // Địa chỉ TCP Signaling tạm thời để trao đổi SDP
use std::sync::Arc; // Chia sẻ RTCDataChannel và RTCPeerConnection giữa các callback async
use tokio::io::{self, AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Notify; // Báo hiệu khi DataChannel đã mở hoàn toàn (on_open)
use webrtc::api::APIBuilder;
use webrtc::data_channel::data_channel_message::DataChannelMessage;
use webrtc::data_channel::RTCDataChannel;
use webrtc::ice_transport::ice_server::RTCIceServer;
use webrtc::peer_connection::configuration::RTCConfiguration;
use webrtc::peer_connection::peer_connection_state::RTCPeerConnectionState;
use webrtc::peer_connection::sdp::session_description::RTCSessionDescription;
use webrtc::peer_connection::RTCPeerConnection;

// Tạo RTCPeerConnection mới với máy chủ STUN của Google để tự khám phá IP/Port xuyên NAT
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

    // Theo dõi trạng thái kết nối P2P (Connecting -> Connected -> Disconnected/Failed)
    pc.on_peer_connection_state_change(Box::new(move |state: RTCPeerConnectionState| {
        println!("[ICE/DTLS STATE] Trang thai ket noi P2P: {state}");
        Box::pin(async {})
    }));

    Ok(pc)
}

// Gắn sự kiện nhận tin nhắn và mở kênh cho DataChannel
fn attach_channel_handlers(dc: &Arc<RTCDataChannel>, opened: Arc<Notify>) {
    let label = dc.label().to_owned();
    let open_label = label.clone();

    dc.on_open(Box::new(move || {
        println!("[DATACHANNEL] Kenh '{open_label}' DA MO! Go tin nhan va nhan Enter de gui P2P:\n");
        opened.notify_one();
        Box::pin(async {})
    }));

    dc.on_message(Box::new(move |msg: DataChannelMessage| {
        let text = String::from_utf8_lossy(&msg.data);
        println!("[P2P <- {label}] {text}");
        Box::pin(async {})
    }));
}

// Vòng lặp đọc bàn phím (stdin) và gửi thẳng qua WebRTC DataChannel
async fn chat_loop(dc: Arc<RTCDataChannel>) -> Result<(), Box<dyn Error>> {
    let mut stdin = BufReader::new(io::stdin()).lines();
    while let Ok(Some(line)) = stdin.next_line().await {
        let text = line.trim();
        if text.is_empty() {
            continue;
        }
        if text == "/quit" {
            break;
        }
        dc.send_text(text.to_string()).await?;
        println!("[ME -> P2P] {text}");
    }
    Ok(())
}

// =========================================================================
// 1. PEER A (OFFER): Tạo DataChannel, gom ICE Candidates và chờ Peer B trao đổi SDP
// =========================================================================
async fn run_offer(signal_addr: SocketAddr) -> Result<(), Box<dyn Error>> {
    let pc = create_peer_connection().await?;
    let opened = Arc::new(Notify::new());

    // Peer A chủ động tạo DataChannel trước khi tạo SDP Offer
    let dc = pc.create_data_channel("rust-p2p-chat", None).await?;
    attach_channel_handlers(&dc, Arc::clone(&opened));

    // Tạo SDP Offer và đặt làm Local Description để bắt đầu gom ICE Candidates từ STUN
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

    // Mở cổng TCP tạm thời chỉ để trao đổi SDP Offer <-> Answer với Peer B
    let listener = TcpListener::bind(signal_addr).await?;
    println!("[PEER A] Da san sang! Dang cho Peer B ket noi Signaling tai {signal_addr}...");
    let (mut sock, peer) = listener.accept().await?;
    println!("[SIGNALING] Peer B ({peer}) da ket noi -> dang trao doi SDP...");

    // Gửi Offer JSON (kèm 4-byte độ dài) -> Nhận lại Answer JSON
    sock.write_u32(offer_json.len() as u32).await?;
    sock.write_all(offer_json.as_bytes()).await?;
    sock.flush().await?;

    let ans_len = sock.read_u32().await? as usize;
    let mut ans_buf = vec![0u8; ans_len];
    sock.read_exact(&mut ans_buf).await?;
    drop(sock); // Đóng hoàn toàn kênh TCP Signaling; từ đây chỉ còn UDP/WebRTC P2P!

    let answer: RTCSessionDescription = serde_json::from_slice(&ans_buf)?;
    pc.set_remote_description(answer).await?;
    println!("[PEER A] Da nap Remote SDP Answer! Dang cho thiet lap kenh DTLS/SCTP...");

    // Chờ DataChannel mở rồi bắt đầu chat P2P
    opened.notified().await;
    chat_loop(dc).await?;
    pc.close().await?;
    Ok(())
}

// =========================================================================
// 2. PEER B (ANSWER): Nhận SDP Offer, trả SDP Answer và nhận DataChannel từ Peer A
// =========================================================================
async fn run_answer(signal_addr: SocketAddr) -> Result<(), Box<dyn Error>> {
    let pc = create_peer_connection().await?;
    let opened = Arc::new(Notify::new());
    let (dc_tx, dc_rx) = tokio::sync::oneshot::channel::<Arc<RTCDataChannel>>();
    let dc_tx = Arc::new(tokio::sync::Mutex::new(Some(dc_tx)));

    // Peer B lắng nghe sự kiện khi Peer A mở DataChannel sang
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

    // Kết nối TCP Signaling tới Peer A để lấy SDP Offer
    println!("[PEER B] Dang ket noi Signaling toi {signal_addr}...");
    let mut sock = TcpStream::connect(signal_addr).await?;
    let offer_len = sock.read_u32().await? as usize;
    let mut offer_buf = vec![0u8; offer_len];
    sock.read_exact(&mut offer_buf).await?;

    let offer: RTCSessionDescription = serde_json::from_slice(&offer_buf)?;
    pc.set_remote_description(offer).await?;

    // Tạo SDP Answer và chờ gom đủ ICE/STUN candidates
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

    // Gửi trả Answer JSON cho Peer A rồi đóng TCP Signaling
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


// 4. Chạy và kiểm tra trên 2 cửa sổ PowerShell
// Terminal 1 (Chạy Peer A — tạo Offer & gom ICE/STUN):
// cargo run -- offer
// Terminal 2 (Chạy Peer B — nhận Offer, gửi Answer & mở DataChannel):
// cargo run -- answer
// Khi cả hai cửa sổ báo [ICE/DTLS STATE] ... connected và [DATACHANNEL] Kenh 'rust-p2p-chat' DA MO!, gõ tin nhắn bất kỳ trên cả 2 cửa sổ để chat trực tiếp P2P qua WebRTC!

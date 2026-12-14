use axum::{
    http::StatusCode,
    response::Html,
    routing::{get, post},
    Json, Router,
};
use std::sync::Arc;
use webrtc::{
    api::{
        media_engine::{MediaEngine, MIME_TYPE_VP8}, // Đăng ký bộ giải mã video VP8
        APIBuilder,
    },
    ice_transport::ice_server::RTCIceServer,
    peer_connection::{
        configuration::RTCConfiguration,
        peer_connection_state::RTCPeerConnectionState,
        sdp::session_description::RTCSessionDescription,
    },
    rtp_transceiver::rtp_codec::RTCRtpCodecCapability,
    track::track_local::{
        track_local_static_rtp::TrackLocalStaticRTP, // Kênh phát gói tin RTP video ra trình duyệt
        TrackLocal,
    },
};

async fn handle_offer(
    Json(offer): Json<RTCSessionDescription>, // Nhận SDP Offer trực tiếp từ trình duyệt qua POST /offer
) -> Result<Json<RTCSessionDescription>, (StatusCode, String)> {
    // 1. Khởi tạo MediaEngine hỗ trợ các codec mặc định (VP8, H264, Opus...)
    let mut m = MediaEngine::default();
    m.register_default_codecs()
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let api = APIBuilder::new().with_media_engine(m).build();

    // 2. Tạo RTCPeerConnection phía Rust
    let config = RTCConfiguration {
        ice_servers: vec![RTCIceServer {
            urls: vec!["stun:stun.l.google.com:19302".to_owned()],
            ..Default::default()
        }],
        ..Default::default()
    };

    let pc = Arc::new(
        api.new_peer_connection(config)
            .await
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?,
    );

    // 3. Tạo 1 Video Track (VP8) và gắn vào PeerConnection để phát về trình duyệt
    let video_track = Arc::new(TrackLocalStaticRTP::new(
        RTCRtpCodecCapability {
            mime_type: MIME_TYPE_VP8.to_owned(),
            ..Default::default()
        },
        "video".to_owned(),
        "webrtc-rs-stream".to_owned(),
    ));

    let rtp_sender = pc
        .add_track(Arc::clone(&video_track) as Arc<dyn TrackLocal + Send + Sync>)
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    // Đọc gói phản hồi RTCP ở nền (bắt buộc để giữ kết nối media ổn định)
    tokio::spawn(async move {
        let mut rtcp_buf = vec![0u8; 1500];
        while let Ok((_, _)) = rtp_sender.read(&mut rtcp_buf).await {}
    });

    // Theo dõi trạng thái kết nối WebRTC phía Rust
    pc.on_peer_connection_state_change(Box::new(move |s: RTCPeerConnectionState| {
        println!("[Rust WebRTC] Trang thai ket noi: {s}");
        Box::pin(async {})
    }));

    // 4. Nạp SDP Offer từ trình duyệt -> Tạo SDP Answer
    pc.set_remote_description(offer)
        .await
        .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;

    let answer = pc
        .create_answer(None)
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    // Gom toàn bộ ICE Candidate vào luôn trong SDP Answer (khỏi cần gửi lẻ qua WebSocket)
    let mut gather_complete = pc.gathering_complete_promise().await;
    pc.set_local_description(answer)
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let _ = gather_complete.recv().await;

    let local_desc = pc
        .local_description()
        .await
        .ok_or((StatusCode::INTERNAL_SERVER_ERROR, "Khong lay duoc SDP Answer".into()))?;

    println!("[Rust WebRTC] Da tra SDP Answer cho trinh duyet.");
    Ok(Json(local_desc))
}

async fn index_page() -> Html<&'static str> {
    Html(r##"<!DOCTYPE html>
<html lang="vi">
<head><meta charset="UTF-8"><title>webrtc-stream | Buoc 1</title></head>
<body style="font-family:sans-serif;max-width:720px;margin:24px auto">
  <h2>webrtc-stream — Buoc 1: Bat tay Rust WebRTC Peer</h2>
  <button onclick="connect()">Ket noi toi Rust Media Server</button>
  <span id="status" style="margin-left:10px;font-weight:bold;color:#b45309">Chua ket noi</span>

  <div style="margin-top:12px">
    <video id="video" autoplay playsinline muted controls style="width:100%;max-width:640px;background:#000"></video>
  </div>
  <pre id="log" style="background:#111;color:#0f0;padding:10px;height:180px;overflow:auto"></pre>

  <script>
    const log = document.getElementById("log");
    const statusEl = document.getElementById("status");
    const videoEl = document.getElementById("video");
    const add = (t) => { log.textContent += t + "\n"; };

    async function connect() {
      const pc = new RTCPeerConnection({
        iceServers: [{ urls: "stun:stun.l.google.com:19302" }]
      });

      // Khai báo trình duyệt chỉ NHẬN luồng video từ server Rust
      pc.addTransceiver("video", { direction: "recvonly" });

      pc.ontrack = (e) => {
        add("[Browser] Da nhan Video Track tu Rust!");
        videoEl.srcObject = e.streams[0];
      };

      pc.onconnectionstatechange = () => {
        statusEl.textContent = pc.connectionState.toUpperCase();
        statusEl.style.color = pc.connectionState === "connected" ? "green" : "#b45309";
        add("[Browser] State: " + pc.connectionState);
      };

      const offer = await pc.createOffer();
      await pc.setLocalDescription(offer);

      add("[Browser] Dang gui SDP Offer len POST /offer...");
      const resp = await fetch("/offer", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(pc.localDescription)
      });

      const answer = await resp.json();
      await pc.setRemoteDescription(answer);
      add("[Browser] Da nap SDP Answer tu Rust!");
    }
  </script>
</body>
</html>"##)
}

#[tokio::main]
async fn main() {
    let app = Router::new()
        .route("/", get(index_page))
        .route("/offer", post(handle_offer));

    let listener = tokio::net::TcpListener::bind("127.0.0.1:8099")
        .await
        .unwrap();
    println!("webrtc-stream dang chay tai http://127.0.0.1:8099");
    axum::serve(listener, app).await.unwrap();
}

// 4. Chạy và kiểm tra
// PowerShell


// cargo run
// (Lần đầu biên dịch webrtc sẽ mất khoảng 1–2 phút vì nhiều crate mạng/mã hóa.)

// Sau khi chạy xong, mở [http://127.0.0.1:8099](http://127.0.0.1:8099) và bấm Ket noi toi Rust Media Server:

// Trên trình duyệt: trạng thái nhảy xanh CONNECTED và log hiện [Browser] Da nhan Video Track tu Rust!.

// Trên PowerShell: hiện [Rust WebRTC] Trang thai ket noi: Connected.

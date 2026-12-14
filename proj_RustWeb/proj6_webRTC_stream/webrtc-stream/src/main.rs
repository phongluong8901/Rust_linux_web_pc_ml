// Sang Bước 3 (bước cuối của webrtc-stream): Thống kê Realtime (Số người đang xem + Bitrate + Gói RTP/giây).

// Ta gom video_track cùng các bộ đếm nguyên tử (AtomicUsize, AtomicU64) vào AppState, mở thêm endpoint GET /stats trả JSON để trình duyệt cập nhật bảng thông số mỗi giây. Mỗi kết nối WebRTC dùng thêm cờ AtomicBool để tăng/giảm chính xác số người xem khi tab mở hoặc đóng.

use axum::{
    extract::State,
    http::StatusCode,
    response::Html,
    routing::{get, post},
    Json, Router,
};
use serde::Serialize; // [M] Serialize dữ liệu thống kê ra JSON cho GET /stats
use std::sync::{
    atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering}, // [M] Bộ đếm lock-free cho viewers, packets, bytes
    Arc,
};
use tokio::net::UdpSocket;
use webrtc::{
    api::{
        media_engine::{MediaEngine, MIME_TYPE_VP8},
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
        track_local_static_rtp::TrackLocalStaticRTP,
        TrackLocal, TrackLocalWriter,
    },
};

struct AppState { // [M] Gom track video và các bộ đếm thống kê vào State dùng chung
    video_track: Arc<TrackLocalStaticRTP>,
    viewers: AtomicUsize,     // Số tab trình duyệt đang kết nối (Connected)
    rtp_packets: AtomicU64,   // Tổng số gói RTP đã nhận từ UDP 5004
    rtp_bytes: AtomicU64,     // Tổng số byte RTP đã nhận (để tính bitrate kbps)
}

#[derive(Serialize)] // [M] Khuôn JSON trả về cho GET /stats
struct StatsResponse {
    viewers: usize,
    rtp_packets: u64,
    rtp_bytes: u64,
}

async fn handle_stats(State(state): State<Arc<AppState>>) -> Json<StatsResponse> { // [M] Endpoint trả thống kê realtime
    Json(StatsResponse {
        viewers: state.viewers.load(Ordering::Relaxed),
        rtp_packets: state.rtp_packets.load(Ordering::Relaxed),
        rtp_bytes: state.rtp_bytes.load(Ordering::Relaxed),
    })
}

async fn handle_offer(
    State(state): State<Arc<AppState>>, // [M] Đọc AppState thay vì chỉ TrackLocalStaticRTP
    Json(offer): Json<RTCSessionDescription>,
) -> Result<Json<RTCSessionDescription>, (StatusCode, String)> {
    let mut m = MediaEngine::default();
    m.register_default_codecs()
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let api = APIBuilder::new().with_media_engine(m).build();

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

    let rtp_sender = pc
        .add_track(Arc::clone(&state.video_track) as Arc<dyn TrackLocal + Send + Sync>)
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    tokio::spawn(async move {
        let mut rtcp_buf = vec![0u8; 1500];
        while let Ok((_, _)) = rtp_sender.read(&mut rtcp_buf).await {}
    });

    // [M] Tự động tăng/giảm số người xem khi kết nối chuyển trạng thái
    let state_for_cb = Arc::clone(&state);
    let counted = Arc::new(AtomicBool::new(false)); // Đảm bảo mỗi kết nối chỉ cộng 1 lần và trừ đúng 1 lần
    pc.on_peer_connection_state_change(Box::new(move |s: RTCPeerConnectionState| {
        println!("[Rust WebRTC] Trang thai ket noi: {s}");
        match s {
            RTCPeerConnectionState::Connected => {
                if !counted.swap(true, Ordering::SeqCst) {
                    let v = state_for_cb.viewers.fetch_add(1, Ordering::SeqCst) + 1;
                    println!("[Stats] Nguoi xem hien tai: {v}");
                }
            }
            RTCPeerConnectionState::Disconnected
            | RTCPeerConnectionState::Failed
            | RTCPeerConnectionState::Closed => {
                if counted.swap(false, Ordering::SeqCst) {
                    let v = state_for_cb.viewers.fetch_sub(1, Ordering::SeqCst) - 1;
                    println!("[Stats] Nguoi xem hien tai: {v}");
                }
            }
            _ => {}
        }
        Box::pin(async {})
    }));

    pc.set_remote_description(offer)
        .await
        .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;

    let answer = pc
        .create_answer(None)
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let mut gather_complete = pc.gathering_complete_promise().await;
    pc.set_local_description(answer)
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let _ = gather_complete.recv().await;

    let local_desc = pc
        .local_description()
        .await
        .ok_or((StatusCode::INTERNAL_SERVER_ERROR, "Khong lay duoc SDP Answer".into()))?;

    Ok(Json(local_desc))
}

async fn index_page() -> Html<&'static str> {
    Html(r##"<!DOCTYPE html>
<html lang="vi">
<head><meta charset="UTF-8"><title>webrtc-stream | Buoc 3: Multi-viewer & Stats</title></head>
<body style="font-family:sans-serif;max-width:720px;margin:24px auto">
  <h2>webrtc-stream — Buoc 3: Live Broadcast &amp; Thong ke Realtime</h2>

  <div style="margin-bottom:10px">
    <button onclick="connect()">Xem Live Stream</button>
    <span id="status" style="margin-left:10px;font-weight:bold;color:#b45309">Chua ket noi</span>
  </div>

  <!-- [M] Thanh hiển thị thống kê realtime từ GET /stats -->
  <div style="display:flex;gap:16px;padding:10px;background:#f3f4f6;border-radius:6px;margin-bottom:12px;font-size:14px">
    <div>Nguoi xem: <b id="stViewers">0</b></div>
    <div>Bitrate: <b id="stBitrate">0 kbps</b></div>
    <div>Goi RTP/s: <b id="stPps">0</b></div>
    <div>Tong goi: <b id="stTotal">0</b></div>
  </div>

  <div>
    <video id="video" autoplay playsinline muted controls style="width:100%;max-width:640px;background:#000"></video>
  </div>
  <pre id="log" style="background:#111;color:#0f0;padding:10px;height:150px;overflow:auto"></pre>

  <script>
    const log = document.getElementById("log");
    const statusEl = document.getElementById("status");
    const videoEl = document.getElementById("video");
    const add = (t) => { log.textContent += t + "\n"; };

    // [M] Cập nhật bảng thống kê mỗi 1 giây
    let prevBytes = 0;
    let prevPackets = 0;
    setInterval(async () => {
      try {
        const res = await fetch("/stats");
        const s = await res.json();
        const kbps = prevBytes > 0 ? (((s.rtp_bytes - prevBytes) * 8) / 1000).toFixed(1) : "0.0";
        const pps = prevPackets > 0 ? (s.rtp_packets - prevPackets) : 0;
        prevBytes = s.rtp_bytes;
        prevPackets = s.rtp_packets;

        document.getElementById("stViewers").textContent = s.viewers;
        document.getElementById("stBitrate").textContent = kbps + " kbps";
        document.getElementById("stPps").textContent = pps;
        document.getElementById("stTotal").textContent = s.rtp_packets;
      } catch (_) {}
    }, 1000);

    async function connect() {
      const pc = new RTCPeerConnection({
        iceServers: [{ urls: "stun:stun.l.google.com:19302" }]
      });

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

      const resp = await fetch("/offer", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(pc.localDescription)
      });

      const answer = await resp.json();
      await pc.setRemoteDescription(answer);
      add("[Browser] Da nap SDP Answer!");
    }
  </script>
</body>
</html>"##)
}

#[tokio::main]
async fn main() {
    let video_track = Arc::new(TrackLocalStaticRTP::new(
        RTCRtpCodecCapability {
            mime_type: MIME_TYPE_VP8.to_owned(),
            ..Default::default()
        },
        "video".to_owned(),
        "webrtc-rs-stream".to_owned(),
    ));

    let state = Arc::new(AppState { // [M] Khởi tạo AppState dùng chung
        video_track,
        viewers: AtomicUsize::new(0),
        rtp_packets: AtomicU64::new(0),
        rtp_bytes: AtomicU64::new(0),
    });

    // Task nền đọc RTP từ UDP 5004 và cộng dồn bộ đếm packets/bytes
    let state_for_udp = Arc::clone(&state);
    tokio::spawn(async move {
        let udp = UdpSocket::bind("127.0.0.1:5004").await.unwrap();
        println!("[UDP RTP] Dang lang nghe luong VP8 RTP tai 127.0.0.1:5004");
        let mut buf = vec![0u8; 1600];
        while let Ok((n, _)) = udp.recv_from(&mut buf).await {
            state_for_udp.rtp_packets.fetch_add(1, Ordering::Relaxed);      // [M] Đếm gói RTP
            state_for_udp.rtp_bytes.fetch_add(n as u64, Ordering::Relaxed); // [M] Đếm byte để tính bitrate
            if let Err(err) = state_for_udp.video_track.write(&buf[..n]).await {
                if webrtc::Error::ErrClosedPipe != err {
                    println!("[UDP RTP] Loi ghi track: {err}");
                }
            }
        }
    });

    let app = Router::new()
        .route("/", get(index_page))
        .route("/offer", post(handle_offer))
        .route("/stats", get(handle_stats)) // [M] Thêm route thống kê realtime
        .with_state(state);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:8099")
        .await
        .unwrap();
    println!("webrtc-stream dang chay tai http://127.0.0.1:8099");
    axum::serve(listener, app).await.unwrap();
}

// 2. Chạy và kiểm tra Multi-viewer
// Tắt server cũ (Ctrl + C) rồi chạy lại cargo run.

// Giữ nguyên (hoặc chạy lại) lệnh ffmpeg bắn luồng VP8 vào UDP 5004:

// PowerShell


// ffmpeg -re -f lavfi -i testsrc=size=640x360:rate=30 -c:v libvpx -deadline realtime -cpu-used 4 -f rtp rtp://127.0.0.1:5004
// Mở 2–3 tab trình duyệt tại [http://127.0.0.1:8099](http://127.0.0.1:8099) rồi bấm Xem Live Stream ở từng tab:

// Thanh thống kê sẽ nhảy Nguoi xem: 1 → 2 → 3, kèm Bitrate (~200–400 kbps) và Goi RTP/s chạy realtime.

// Thử đóng 1 tab: sau vài giây WebRTC phát hiện mất kết nối và tự giảm Nguoi xem xuống.

// Xong bước này là bạn đã hoàn thành trọn vẹn Nhóm 6 (WebRTC & Media Streaming) với cả 2 mảng: p2p-drop (Signaling + P2P DataChannel gửi file) và webrtc-stream (webrtc-rs Media Server phát video độ trễ thấp đa người xem).

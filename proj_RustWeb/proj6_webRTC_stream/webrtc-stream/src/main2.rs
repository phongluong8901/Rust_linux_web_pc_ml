// Sang Bước 2: Mở cổng UDP 5004 nhận luồng Video RTP (VP8) và phát hình thật lên trình duyệt.

// Ta đưa TrackLocalStaticRTP lên State dùng chung trong main(), chạy 1 task nền đọc từng gói RTP từ 127.0.0.1:5004 rồi bơm thẳng vào video_track.write(...). Mọi trình duyệt kết nối vào /offer sẽ gắn chung track này và xem được hình ảnh realtime với độ trễ cực thấp.

use axum::{
    extract::State, // [M] Lấy video_track dùng chung từ Router State
    http::StatusCode,
    response::Html,
    routing::{get, post},
    Json,
    Router,
};
use std::sync::Arc;
use tokio::net::UdpSocket; // [M] Mở cổng UDP 5004 nhận gói tin RTP từ FFmpeg
use webrtc::{
    api::{
        media_engine::{MediaEngine, MIME_TYPE_VP8},
        APIBuilder,
    },
    ice_transport::ice_server::RTCIceServer,
    peer_connection::{
        configuration::RTCConfiguration, peer_connection_state::RTCPeerConnectionState,
        sdp::session_description::RTCSessionDescription,
    },
    rtp_transceiver::rtp_codec::RTCRtpCodecCapability,
    track::track_local::{
        track_local_static_rtp::TrackLocalStaticRTP,
        TrackLocal,
        TrackLocalWriter, // [M] Trait cung cấp hàm .write() để bơm gói RTP vào track
    },
};

async fn handle_offer(
    State(video_track): State<Arc<TrackLocalStaticRTP>>, // [M] Nhận track dùng chung thay vì tạo mới mỗi lần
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

    // [M] Gắn track dùng chung (đang nhận dữ liệu từ UDP 5004) vào kết nối WebRTC này
    let rtp_sender = pc
        .add_track(Arc::clone(&video_track) as Arc<dyn TrackLocal + Send + Sync>)
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    tokio::spawn(async move {
        let mut rtcp_buf = vec![0u8; 1500];
        while let Ok((_, _)) = rtp_sender.read(&mut rtcp_buf).await {}
    });

    pc.on_peer_connection_state_change(Box::new(move |s: RTCPeerConnectionState| {
        println!("[Rust WebRTC] Trang thai ket noi: {s}");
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

    println!("[Rust WebRTC] Da tra SDP Answer cho trinh duyet.");
    Ok(Json(local_desc))
}

async fn index_page() -> Html<&'static str> {
    Html(r##"<!DOCTYPE html>
<html lang="vi">
<head><meta charset="UTF-8"><title>webrtc-stream | Buoc 2: Live Video</title></head>
<body style="font-family:sans-serif;max-width:720px;margin:24px auto">
  <h2>webrtc-stream — Buoc 2: Phat Video RTP (UDP 5004) len WebRTC</h2>
  <button onclick="connect()">Xem Live Stream</button>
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
      add("[Browser] Da nap SDP Answer! Dang cho khung hinh tu UDP 5004...");
    }
  </script>
</body>
</html>"##)
}

#[tokio::main]
async fn main() {
    // [M] Tạo 1 Video Track VP8 dùng chung cho toàn server
    let video_track = Arc::new(TrackLocalStaticRTP::new(
        RTCRtpCodecCapability {
            mime_type: MIME_TYPE_VP8.to_owned(),
            ..Default::default()
        },
        "video".to_owned(),
        "webrtc-rs-stream".to_owned(),
    ));

    // [M] Task nền: mở cổng UDP 5004 đọc gói RTP từ FFmpeg và đẩy thẳng vào video_track
    let track_for_udp = Arc::clone(&video_track);
    tokio::spawn(async move {
        let udp = UdpSocket::bind("127.0.0.1:5004").await.unwrap();
        println!("[UDP RTP] Dang lang nghe luong VP8 RTP tai 127.0.0.1:5004");
        let mut buf = vec![0u8; 1600]; // Kích thước tối đa 1 gói RTP chuẩn (MTU ~1500 byte)
        while let Ok((n, _)) = udp.recv_from(&mut buf).await {
            if let Err(err) = track_for_udp.write(&buf[..n]).await {
                if webrtc::Error::ErrClosedPipe != err {
                    println!("[UDP RTP] Loi ghi track: {err}");
                }
            }
        }
    });

    let app = Router::new()
        .route("/", get(index_page))
        .route("/offer", post(handle_offer))
        .with_state(video_track); // [M] Truyền video_track vào Router State

    let listener = tokio::net::TcpListener::bind("127.0.0.1:8099")
        .await
        .unwrap();
    println!("webrtc-stream dang chay tai http://127.0.0.1:8099");
    axum::serve(listener, app).await.unwrap();
}

// 2. Chạy và phát video thật
// Cửa sổ PowerShell 1 (chạy Rust server):

// PowerShell


// cargo run
// Mở trình duyệt tại [http://127.0.0.1:8099](http://127.0.0.1:8099) và bấm Xem Live Stream (chờ hiện CONNECTED).

// Cửa sổ PowerShell 2 (dùng ffmpeg bơm luồng video test VP8 kèm đồng hồ đếm giây vào cổng UDP 5004):

// PowerShell


// ffmpeg -re -f lavfi -i testsrc=size=640x360:rate=30 -c:v libvpx -deadline realtime -cpu-used 4 -f rtp rtp://127.0.0.1:5004
// (Nếu máy chưa có ffmpeg, cài nhanh bằng winget install Gyan.FFmpeg rồi mở lại PowerShell).

// Ngay khi ffmpeg chạy, thẻ <video> trên trình duyệt sẽ lên hình màu kèm đồng hồ đếm giây chạy mượt theo thời gian thực. Bạn thậm chí có thể mở thử 2–3 tab cùng lúc bấm Xem Live Stream — tất cả đều xem chung 1 luồng phát từ Rust.

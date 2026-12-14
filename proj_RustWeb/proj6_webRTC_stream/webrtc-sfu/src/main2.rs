// Sang Bước 2: Thêm POST /subscribe — Chuyển tiếp luồng RTP từ Publisher sang nhiều người xem (SFU Forwarding).

// Cơ chế lõi của một SFU (Selective Forwarding Unit):

// Khi Tab 1 (Publisher) bắt đầu phát, Rust tạo một TrackLocalStaticRTP có đúng codec mà trình duyệt gửi lên, lưu vào SfuState, rồi liên tục chuyển tiếp từng gói rtp_pkt từ TrackRemote sang TrackLocalStaticRTP.

// Khi Tab 2, Tab 3... (Subscriber) gọi POST /subscribe, Rust lấy TrackLocalStaticRTP đó gắn vào PeerConnection của từng người xem — không giải mã/mã hóa lại video nên cực nhẹ CPU và độ trễ rất thấp.

use axum::{
    extract::State, // [M] Chia sẻ TrackLocalStaticRTP giữa /publish và /subscribe
    http::StatusCode,
    response::Html,
    routing::{get, post},
    Json, Router,
};
use std::sync::Arc;
use tokio::sync::RwLock; // [M] Khóa đọc/ghi bất đồng bộ lưu track hiện tại của Publisher
use webrtc::{
    api::{media_engine::MediaEngine, APIBuilder},
    ice_transport::ice_server::RTCIceServer,
    peer_connection::{
        configuration::RTCConfiguration,
        peer_connection_state::RTCPeerConnectionState,
        sdp::session_description::RTCSessionDescription,
    },
    rtp_transceiver::{rtp_receiver::RTCRtpReceiver, RTCRtpTransceiver},
    track::{
        track_local::{
            track_local_static_rtp::TrackLocalStaticRTP, // [M] Track đầu ra phát tới các Subscriber
            TrackLocal, TrackLocalWriter,                // [M] Cung cấp hàm .write_rtp()
        },
        track_remote::TrackRemote,
    },
};

struct SfuState { // [M] Lưu track video đang phát (None nếu chưa có ai publish)
    video_track: RwLock<Option<Arc<TrackLocalStaticRTP>>>,
}

async fn handle_publish(
    State(state): State<Arc<SfuState>>, // [M] Nhận State để lưu local_track khi Publisher gửi lên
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

    let state_for_track = Arc::clone(&state);
    pc.on_track(Box::new(
        move |track: Arc<TrackRemote>,
              _receiver: Arc<RTCRtpReceiver>,
              _transceiver: Arc<RTCRtpTransceiver>| {
            let state_inner = Arc::clone(&state_for_track);
            println!(
                "[SFU] Nhan duoc Track tu Publisher! Codec: {} | SSRC: {}",
                track.codec().capability.mime_type,
                track.ssrc()
            );

            tokio::spawn(async move {
                // [M] Tạo TrackLocal khớp đúng codec của Publisher và lưu vào State
                let local_track = Arc::new(TrackLocalStaticRTP::new(
                    track.codec().capability,
                    "video".to_owned(),
                    "sfu-stream".to_owned(),
                ));
                *state_inner.video_track.write().await = Some(Arc::clone(&local_track));
                println!("[SFU] Da san sang chuyen tiep cho cac Subscriber!");

                // [M] Vòng lặp chuyển tiếp: đọc gói RTP từ Publisher -> ghi thẳng sang local_track
                while let Ok((rtp_pkt, _)) = track.read_rtp().await {
                    if let Err(err) = local_track.write_rtp(&rtp_pkt).await {
                        if webrtc::Error::ErrClosedPipe != err {
                            println!("[SFU] Loi chuyen tiep RTP: {err}");
                        }
                    }
                }

                // [M] Khi Publisher ngừng phát -> xóa track khỏi State
                *state_inner.video_track.write().await = None;
                println!("[SFU] Publisher da ngung phat Track.");
            });

            Box::pin(async {})
        },
    ));

    pc.on_peer_connection_state_change(Box::new(move |s: RTCPeerConnectionState| {
        println!("[SFU Publisher] Trang thai ket noi: {s}");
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

async fn handle_subscribe( // [M] Endpoint mới cho các tab người xem (Subscriber)
    State(state): State<Arc<SfuState>>,
    Json(offer): Json<RTCSessionDescription>,
) -> Result<Json<RTCSessionDescription>, (StatusCode, String)> {
    // [M] Kiểm tra xem đã có Publisher nào đang phát chưa
    let local_track = state
        .video_track
        .read()
        .await
        .clone()
        .ok_or((StatusCode::NOT_FOUND, "Chua co Publisher nao dang phat!".into()))?;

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

    // [M] Gắn local_track dùng chung vào kết nối của Subscriber
    let rtp_sender = pc
        .add_track(local_track as Arc<dyn TrackLocal + Send + Sync>)
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    // [M] Đọc RTCP ở nền để giữ luồng media ổn định
    tokio::spawn(async move {
        let mut rtcp_buf = vec![0u8; 1500];
        while let Ok((_, _)) = rtp_sender.read(&mut rtcp_buf).await {}
    });

    pc.on_peer_connection_state_change(Box::new(move |s: RTCPeerConnectionState| {
        println!("[SFU Subscriber] Trang thai ket noi: {s}");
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
<head><meta charset="UTF-8"><title>webrtc-sfu | Buoc 2: Publish &amp; Subscribe</title></head>
<body style="font-family:sans-serif;max-width:960px;margin:24px auto">
  <h2>webrtc-sfu — Buoc 2: Chuyen tiep Video (1 Publisher -> Nhieu Subscriber)</h2>

  <div style="display:flex;gap:20px;flex-wrap:wrap">
    <!-- Khu vực Publisher -->
    <div style="flex:1;min-width:300px;border:1px solid #ccc;padding:12px;border-radius:6px">
      <h3>1. Publisher (Tab 1)</h3>
      <button onclick="publishCanvas()">Phat Canvas</button>
      <button onclick="publishWebcam()">Phat Webcam</button>
      <span id="pubStatus" style="margin-left:8px;font-weight:bold;color:#b45309">Chua phat</span>
      <canvas id="fakeCam" width="480" height="270" style="display:none"></canvas>
      <video id="localVideo" autoplay playsinline muted style="width:100%;background:#000;margin-top:10px;border-radius:4px"></video>
    </div>

    <!-- [M] Khu vực Subscriber -->
    <div style="flex:1;min-width:300px;border:1px solid #ccc;padding:12px;border-radius:6px">
      <h3>2. Subscriber (Tab 2, 3...)</h3>
      <button onclick="subscribe()">Xem Live tu SFU</button>
      <span id="subStatus" style="margin-left:8px;font-weight:bold;color:#b45309">Chua xem</span>
      <video id="remoteVideo" autoplay playsinline muted controls style="width:100%;background:#000;margin-top:10px;border-radius:4px"></video>
    </div>
  </div>

  <pre id="log" style="background:#111;color:#0f0;padding:10px;height:150px;overflow:auto;margin-top:14px"></pre>

  <script>
    const log = document.getElementById("log");
    const add = (t) => { log.textContent += t + "\n"; log.scrollTop = log.scrollHeight; };

    function startFakeCanvasStream() {
      const canvas = document.getElementById("fakeCam");
      const ctx = canvas.getContext("2d");
      let x = 40;
      setInterval(() => {
        ctx.fillStyle = "#0f172a";
        ctx.fillRect(0, 0, canvas.width, canvas.height);
        ctx.fillStyle = "#38bdf8";
        ctx.font = "bold 28px monospace";
        ctx.fillText("RUST SFU LIVE", 120, 90);
        ctx.fillStyle = "#facc15";
        ctx.fillText(new Date().toLocaleTimeString(), 155, 145);
        ctx.fillStyle = "#22c55e";
        ctx.beginPath();
        ctx.arc(x, 210, 18, 0, Math.PI * 2);
        ctx.fill();
        x = (x + 6) % (canvas.width - 40) + 20;
      }, 33);
      return canvas.captureStream(30);
    }

    async function publishStream(stream) {
      document.getElementById("localVideo").srcObject = stream;
      const statusEl = document.getElementById("pubStatus");
      const pc = new RTCPeerConnection({ iceServers: [{ urls: "stun:stun.l.google.com:19302" }] });

      stream.getTracks().forEach((t) => pc.addTrack(t, stream));
      pc.onconnectionstatechange = () => {
        statusEl.textContent = pc.connectionState.toUpperCase();
        statusEl.style.color = pc.connectionState === "connected" ? "green" : "#b45309";
      };

      const offer = await pc.createOffer();
      await pc.setLocalDescription(offer);
      const resp = await fetch("/publish", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(pc.localDescription)
      });
      await pc.setRemoteDescription(await resp.json());
      add("[Publisher] Dang phat video len Rust SFU!");
    }

    async function publishCanvas() { await publishStream(startFakeCanvasStream()); }
    async function publishWebcam() {
      await publishStream(await navigator.mediaDevices.getUserMedia({ video: true, audio: false }));
    }

    // [M] Hàm kết nối Subscriber tới POST /subscribe
    async function subscribe() {
      const statusEl = document.getElementById("subStatus");
      const remoteVideo = document.getElementById("remoteVideo");
      const pc = new RTCPeerConnection({ iceServers: [{ urls: "stun:stun.l.google.com:19302" }] });

      pc.addTransceiver("video", { direction: "recvonly" });
      pc.ontrack = (e) => {
        add("[Subscriber] Da nhan luong video tu Rust SFU!");
        remoteVideo.srcObject = e.streams[0];
      };
      pc.onconnectionstatechange = () => {
        statusEl.textContent = pc.connectionState.toUpperCase();
        statusEl.style.color = pc.connectionState === "connected" ? "green" : "#b45309";
      };

      const offer = await pc.createOffer();
      await pc.setLocalDescription(offer);
      const resp = await fetch("/subscribe", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(pc.localDescription)
      });
      if (!resp.ok) {
        add("[Subscriber] Loi: " + await resp.text());
        return;
      }
      await pc.setRemoteDescription(await resp.json());
      add("[Subscriber] Da nap SDP Answer! Dang cho Keyframe...");
    }
  </script>
</body>
</html>"##)
}

#[tokio::main]
async fn main() {
    let state = Arc::new(SfuState { // [M] Khởi tạo State dùng chung cho SFU
        video_track: RwLock::new(None),
    });

    let app = Router::new()
        .route("/", get(index_page))
        .route("/publish", post(handle_publish))
        .route("/subscribe", post(handle_subscribe)) // [M] Thêm route cho người xem
        .with_state(state);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:8100")
        .await
        .unwrap();
    println!("webrtc-sfu dang chay tai http://127.0.0.1:8100");
    axum::serve(listener, app).await.unwrap();
}

// 2. Chạy và kiểm tra
// Tắt server cũ (Ctrl + C) rồi chạy lại:

// PowerShell


// cargo run
// Mở Tab 1 tại [http://127.0.0.1:8100](http://127.0.0.1:8100) → bấm Phat Canvas (hoặc Phat Webcam).

// Mở Tab 2 (và Tab 3) cùng địa chỉ [http://127.0.0.1:8100](http://127.0.0.1:8100) → bấm Xem Live tu SFU.

// Bạn sẽ thấy hình ảnh từ Tab 1 chảy qua Rust SFU sang Tab 2, Tab 3.

// (Lưu ý nhỏ: nếu bạn đợi 10–15 giây sau khi Tab 1 phát mới bấm Xem ở Tab 2, màn hình có thể hơi đen vài giây chờ Keyframe — đó chính là vấn đề ta sẽ xử lý triệt để ở Bước 3 (bước cuối): Gửi gói RTCP PLI để ép Publisher nhả Keyframe ngay lập tức).

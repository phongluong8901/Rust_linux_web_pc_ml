// Sang Bước 3 (bước cuối của webrtc-sfu): Gửi gói RTCP PLI (Picture Loss Indication) để ép Publisher nhả Keyframe ngay khi có người xem mới.

// Trong video nén (VP8/H.264), phần lớn khung hình chỉ chứa phần thay đổi so với khung trước (Delta frame). Người xem vào sau nếu chỉ nhận Delta frame sẽ bị màn hình đen cho đến khi gặp Keyframe kế tiếp.
// Giải pháp chuẩn của các SFU (LiveKit, Pion, Mediasoup):

// Lưu thêm tokio::sync::Notify trong SfuState.

// Khi Subscriber mới chuyển sang trạng thái Connected, gọi pli_notify.notify_waiters().

// Task nền phía Publisher lập tức gửi gói PictureLossIndication (RTCP PLI) ngược về trình duyệt Publisher (kèm chu kỳ dự phòng mỗi 3 giây) để ép nhả Keyframe ngay lập tức.

use axum::{
    extract::State,
    http::StatusCode,
    response::Html,
    routing::{get, post},
    Json, Router,
};
use std::sync::Arc;
use std::time::Duration; // [M] Nhịp gửi PLI dự phòng mỗi 3 giây
use tokio::sync::{Notify, RwLock}; // [M] Thêm Notify để kích hoạt PLI ngay khi có Subscriber mới
use webrtc::{
    api::{media_engine::MediaEngine, APIBuilder},
    ice_transport::ice_server::RTCIceServer,
    peer_connection::{
        configuration::RTCConfiguration,
        peer_connection_state::RTCPeerConnectionState,
        sdp::session_description::RTCSessionDescription,
    },
    rtcp::payload_feedbacks::picture_loss_indication::PictureLossIndication, // [M] Gói RTCP yêu cầu Publisher gửi Keyframe
    rtp_transceiver::{rtp_receiver::RTCRtpReceiver, RTCRtpTransceiver},
    track::{
        track_local::{
            track_local_static_rtp::TrackLocalStaticRTP,
            TrackLocal, TrackLocalWriter,
        },
        track_remote::TrackRemote,
    },
};

struct SfuState {
    video_track: RwLock<Option<Arc<TrackLocalStaticRTP>>>,
    pli_notify: Notify, // [M] Tín hiệu báo cho Publisher biết vừa có người xem mới vào
}

async fn handle_publish(
    State(state): State<Arc<SfuState>>,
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
    let pc_weak = Arc::downgrade(&pc); // [M] Dùng Weak reference để gửi RTCP mà không gây rò rỉ bộ nhớ (vòng tham chiếu)

    pc.on_track(Box::new(
        move |track: Arc<TrackRemote>,
              _receiver: Arc<RTCRtpReceiver>,
              _transceiver: Arc<RTCRtpTransceiver>| {
            let state_inner = Arc::clone(&state_for_track);
            let pc_weak_inner = pc_weak.clone();
            let media_ssrc = track.ssrc(); // [M] Lấy SSRC của luồng video để điền vào gói PLI

            println!(
                "[SFU] Nhan duoc Track tu Publisher! Codec: {} | SSRC: {}",
                track.codec().capability.mime_type,
                media_ssrc
            );

            // [M] Task nền: gửi gói RTCP PLI ngay khi có Subscriber mới HOẶC định kỳ mỗi 3 giây
            let state_for_pli = Arc::clone(&state_inner);
            tokio::spawn(async move {
                let mut ticker = tokio::time::interval(Duration::from_secs(3));
                loop {
                    tokio::select! {
                        _ = ticker.tick() => {}
                        _ = state_for_pli.pli_notify.notified() => {
                            println!("[SFU PLI] Co Subscriber moi -> gui PLI ep Publisher nha Keyframe ngay!");
                        }
                    }

                    let Some(pc_ref) = pc_weak_inner.upgrade() else {
                        break; // Publisher đã ngắt kết nối
                    };

                    if pc_ref
                        .write_rtcp(&[Box::new(PictureLossIndication {
                            sender_ssrc: 0,
                            media_ssrc,
                        })])
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
            });

            tokio::spawn(async move {
                let local_track = Arc::new(TrackLocalStaticRTP::new(
                    track.codec().capability,
                    "video".to_owned(),
                    "sfu-stream".to_owned(),
                ));
                *state_inner.video_track.write().await = Some(Arc::clone(&local_track));
                println!("[SFU] Da san sang chuyen tiep cho cac Subscriber!");

                while let Ok((rtp_pkt, _)) = track.read_rtp().await {
                    if let Err(err) = local_track.write_rtp(&rtp_pkt).await {
                        if webrtc::Error::ErrClosedPipe != err {
                            println!("[SFU] Loi chuyen tiep RTP: {err}");
                        }
                    }
                }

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

async fn handle_subscribe(
    State(state): State<Arc<SfuState>>,
    Json(offer): Json<RTCSessionDescription>,
) -> Result<Json<RTCSessionDescription>, (StatusCode, String)> {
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

    let rtp_sender = pc
        .add_track(local_track as Arc<dyn TrackLocal + Send + Sync>)
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    tokio::spawn(async move {
        let mut rtcp_buf = vec![0u8; 1500];
        while let Ok((_, _)) = rtp_sender.read(&mut rtcp_buf).await {}
    });

    // [M] Vừa kết nối xong -> đánh thức pli_notify để ép Publisher gửi Keyframe ngay
    let state_for_cb = Arc::clone(&state);
    pc.on_peer_connection_state_change(Box::new(move |s: RTCPeerConnectionState| {
        println!("[SFU Subscriber] Trang thai ket noi: {s}");
        if s == RTCPeerConnectionState::Connected {
            state_for_cb.pli_notify.notify_waiters();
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
<head><meta charset="UTF-8"><title>webrtc-sfu | Buoc 3: RTCP PLI Instant Join</title></head>
<body style="font-family:sans-serif;max-width:960px;margin:24px auto">
  <h2>webrtc-sfu — Buoc 3: SFU Hoan Chinh (RTCP PLI Keyframe)</h2>

  <div style="display:flex;gap:20px;flex-wrap:wrap">
    <div style="flex:1;min-width:300px;border:1px solid #ccc;padding:12px;border-radius:6px">
      <h3>1. Publisher (Tab 1)</h3>
      <button onclick="publishCanvas()">Phat Canvas</button>
      <button onclick="publishWebcam()">Phat Webcam</button>
      <span id="pubStatus" style="margin-left:8px;font-weight:bold;color:#b45309">Chua phat</span>
      <canvas id="fakeCam" width="480" height="270" style="display:none"></canvas>
      <video id="localVideo" autoplay playsinline muted style="width:100%;background:#000;margin-top:10px;border-radius:4px"></video>
    </div>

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
      add("[Subscriber] Da nap SDP Answer -> cho PLI Keyframe...");
    }
  </script>
</body>
</html>"##)
}

#[tokio::main]
async fn main() {
    let state = Arc::new(SfuState {
        video_track: RwLock::new(None),
        pli_notify: Notify::new(), // [M] Khởi tạo kênh thông báo PLI
    });

    let app = Router::new()
        .route("/", get(index_page))
        .route("/publish", post(handle_publish))
        .route("/subscribe", post(handle_subscribe))
        .with_state(state);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:8100")
        .await
        .unwrap();
    println!("webrtc-sfu dang chay tai http://127.0.0.1:8100");
    axum::serve(listener, app).await.unwrap();
}

// 2. Chạy và kiểm tra
// Tắt server cũ (Ctrl + C) rồi chạy lại cargo run.

// Mở Tab 1 tại [http://127.0.0.1:8100](http://127.0.0.1:8100) → bấm Phat Canvas và đợi khoảng 10 giây.

// Mở Tab 2 (hoặc Tab 3) → bấm Xem Live tu SFU:

// Trên PowerShell sẽ hiện ngay [SFU PLI] Co Subscriber moi -> gui PLI ep Publisher nha Keyframe ngay!.

// Trên Tab 2, video lên hình tức thì mà không bị đen màn hình chờ đợi.

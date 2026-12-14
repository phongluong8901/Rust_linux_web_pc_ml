// --- 1. IMPORT CÁC THƯ VIỆN CẦN THIẾT ---
use axum::{
    http::StatusCode,     // Các mã trạng thái HTTP (200 OK, 400 Bad Request, 500...)
    response::Html,       // Kiểu trả về trang HTML cho trình duyệt
    routing::{get, post}, // Định nghĩa route GET và POST
    Json,
    Router, // Parse/trả về JSON và bộ định tuyến Router
};
use std::sync::Arc; // Con trỏ thông minh đếm tham chiếu, giúp chia sẻ dữ liệu an toàn giữa các task async
use webrtc::{
    api::{
        media_engine::MediaEngine, // Bộ quản lý các codec âm thanh/hình ảnh (VP8, H264, Opus...)
        APIBuilder,                // Công cụ lắp ráp cấu hình để tạo đối tượng API WebRTC
    },
    ice_transport::ice_server::RTCIceServer, // Cấu hình máy chủ STUN/TURN để tìm đường đi mạng xuyên NAT
    peer_connection::{
        configuration::RTCConfiguration, // Struct chứa cấu hình cho kết nối WebRTC
        peer_connection_state::RTCPeerConnectionState, // Enum trạng thái kết nối (Connecting, Connected, Disconnected...)
        sdp::session_description::RTCSessionDescription, // Struct đại diện cho gói SDP Offer / Answer
    },
    rtp_transceiver::{
        rtp_receiver::RTCRtpReceiver, // Đối tượng quản lý việc nhận luồng RTP từ phía gửi
        RTCRtpTransceiver, // Đối tượng ghép cặp giữa 1 đầu gửi (sender) và 1 đầu nhận (receiver)
    },
    track::track_remote::TrackRemote, // Đại diện cho luồng video/audio thực tế đang chảy từ trình duyệt lên Server
};

// --- 2. HANDLER XỬ LÝ PUBLISH (POST /publish) ---
async fn handle_publish(
    Json(offer): Json<RTCSessionDescription>, // Axum tự động parse JSON body từ trình duyệt thành SDP Offer
) -> Result<Json<RTCSessionDescription>, (StatusCode, String)> { // Trả về SDP Answer (JSON) hoặc mã lỗi HTTP + chuỗi mô tả

    // Khởi tạo MediaEngine rỗng và đăng ký toàn bộ codec mặc định (VP8, VP9, H264, Opus...)
    let mut m = MediaEngine::default();
    m.register_default_codecs()
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?; // Nếu lỗi thì đổi thành HTTP 500

    // Xây dựng đối tượng API WebRTC gắn kèm MediaEngine vừa tạo
    let api = APIBuilder::new().with_media_engine(m).build();

    // Cấu hình PeerConnection: khai báo STUN server miễn phí của Google để tìm IP/Port công khai
    let config = RTCConfiguration {
        ice_servers: vec![RTCIceServer {
            urls: vec!["stun:stun.l.google.com:19302".to_owned()],
            ..Default::default()          // Các trường còn lại (username, credential...) để mặc định
        }],
        ..Default::default()
    };

    // Tạo đối tượng RTCPeerConnection phía Rust và bọc trong Arc để dùng chung trong các callback async
    let pc = Arc::new(
        api.new_peer_connection(config)
            .await
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?,
    );

    // Đăng ký callback: tự động kích hoạt ngay khi trình duyệt bắt đầu đẩy 1 luồng Video/Audio lên Server
    pc.on_track(Box::new(
        move |track: Arc<TrackRemote>,              // Luồng media nhận được
              _receiver: Arc<RTCRtpReceiver>,       // Không dùng tới nên thêm dấu gạch dưới '_'
              _transceiver: Arc<RTCRtpTransceiver>| {
            println!(
                "[SFU] Nhan duoc Track tu Publisher! Codec: {} | SSRC: {}",
                track.codec().capability.mime_type, // In ra loại codec trình duyệt đang phát (vd: video/VP8)
                track.ssrc()                        // In ra mã định danh luồng RTP (Synchronization Source)
            );

            // Tách 1 task nền (không chặn luồng chính) để đọc liên tục từng gói tin RTP
            tokio::spawn(async move {
                let mut count: u64 = 0;             // Biến đếm tổng số gói RTP đã nhận
                while let Ok((rtp_pkt, _)) = track.read_rtp().await { // Chờ và đọc từng gói RTP
                    count += 1;
                    if count % 60 == 0 {            // Cứ mỗi 60 gói in log 1 lần để đỡ trôi màn hình
                        println!(
                            "[SFU] Da nhan {} goi RTP (seq={}, payload={} bytes)",
                            count,
                            rtp_pkt.header.sequence_number, // Số thứ tự gói tin (dùng để ghép đúng thứ tự/phát hiện mất gói)
                            rtp_pkt.payload.len()           // Kích thước dữ liệu video (byte) trong gói này
                        );
                    }
                }
                println!("[SFU] Publisher da ngung phat Track."); // Thoát vòng lặp khi trình duyệt đóng tab/tắt luồng
            });

            Box::pin(async {}) // Callback của webrtc-rs bắt buộc trả về một Pinned Future
        },
    ));

    // Đăng ký callback theo dõi trạng thái kết nối WebRTC (New -> Connecting -> Connected -> Disconnected)
    pc.on_peer_connection_state_change(Box::new(move |s: RTCPeerConnectionState| {
        println!("[SFU Publisher] Trang thai ket noi: {s}");
        Box::pin(async {})
    }));

    // Bước 1 bắt tay SDP: Nạp bản mô tả (Offer) của trình duyệt vào PeerConnection phía Rust
    pc.set_remote_description(offer)
        .await
        .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?; // Offer sai định dạng -> trả HTTP 400

    // Bước 2 bắt tay SDP: Server Rust tự tạo bản phản hồi (Answer) tương thích với Offer
    let answer = pc
        .create_answer(None)
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    // Tạo kênh chờ cho tới khi Rust gom xong toàn bộ ICE Candidate (địa chỉ IP/Port khả dụng)
    let mut gather_complete = pc.gathering_complete_promise().await;

    // Bước 3 bắt tay SDP: Lưu Answer làm mô tả cục bộ (hành động này tự kích hoạt quá trình gom ICE)
    pc.set_local_description(answer)
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    // Đứng chờ gom xong hết ICE rồi mới trả Answer (kiểu Non-Trickle ICE -> không cần WebSocket gửi lẻ ICE)
    let _ = gather_complete.recv().await;

    // Lấy lại bản SDP Answer hoàn chỉnh (đã nhúng sẵn toàn bộ ICE Candidate bên trong)
    let local_desc = pc
        .local_description()
        .await
        .ok_or((StatusCode::INTERNAL_SERVER_ERROR, "Khong lay duoc SDP Answer".into()))?;

    Ok(Json(local_desc)) // Trả SDP Answer dạng JSON về cho trình duyệt
}

// --- 3. TRANG WEB TEST GIAO DIỆN (GET /) ---
async fn index_page() -> Html<&'static str> {
    // Dùng r##"..."## (2 dấu #) để bên trong chuỗi HTML/JS có thể chứa màu hex "#b45309" mà không bị lỗi cú pháp Rust
    Html(r##"<!DOCTYPE html>
<html lang="vi">
<head><meta charset="UTF-8"><title>webrtc-sfu | Buoc 1: Publish</title></head>
<body style="font-family:sans-serif;max-width:720px;margin:24px auto">
  <h2>webrtc-sfu — Buoc 1: Phat Video tu Trinh duyet len Rust SFU</h2>

  <div style="margin-bottom:12px">
    <button onclick="publishCanvas()">Phat Canvas (Gia lap Camera)</button>
    <button onclick="publishWebcam()">Phat Webcam that</button>
    <span id="status" style="margin-left:10px;font-weight:bold;color:#b45309">Chua phat</span>
  </div>

  <!-- Thẻ canvas ẩn: dùng JS vẽ hình chuyển động rồi xuất thành luồng video giả lập camera -->
  <canvas id="fakeCam" width="480" height="270" style="display:none"></canvas>
  <!-- Thẻ video xem trước luồng đang phát đi -->
  <video id="localVideo" autoplay playsinline muted style="width:100%;max-width:480px;background:#000;border-radius:6px"></video>
  <pre id="log" style="background:#111;color:#0f0;padding:10px;height:160px;overflow:auto"></pre>

  <script>
    const log = document.getElementById("log");
    const statusEl = document.getElementById("status");
    const localVideo = document.getElementById("localVideo");
    const add = (t) => { log.textContent += t + "\n"; };

    // Hàm tạo luồng MediaStream giả lập từ Canvas (30 khung hình/giây)
    function startFakeCanvasStream() {
      const canvas = document.getElementById("fakeCam");
      const ctx = canvas.getContext("2d");
      let x = 40;
      setInterval(() => {
        ctx.fillStyle = "#0f172a";                  // Tô nền xanh đen
        ctx.fillRect(0, 0, canvas.width, canvas.height);
        ctx.fillStyle = "#38bdf8";                  // Vẽ tiêu đề
        ctx.font = "bold 28px monospace";
        ctx.fillText("RUST SFU LIVE", 120, 90);
        ctx.fillStyle = "#facc15";                  // Vẽ đồng hồ thời gian thực để dễ đo độ trễ
        ctx.fillText(new Date().toLocaleTimeString(), 155, 145);
        ctx.fillStyle = "#22c55e";                  // Vẽ chấm tròn xanh chạy ngang
        ctx.beginPath();
        ctx.arc(x, 210, 18, 0, Math.PI * 2);
        ctx.fill();
        x = (x + 6) % (canvas.width - 40) + 20;     // Cập nhật tọa độ X cho khung hình tiếp theo
      }, 33);                                       // 1000ms / 30fps ≈ 33ms
      return canvas.captureStream(30);              // Biến thẻ canvas thành MediaStream chuẩn WebRTC
    }

    // Hàm dùng chung để đẩy bất kỳ MediaStream nào (Canvas hoặc Webcam) lên Rust SFU
    async function publishStream(stream) {
      localVideo.srcObject = stream;                // Hiển thị xem trước lên thẻ <video>
      const pc = new RTCPeerConnection({
        iceServers: [{ urls: "stun:stun.l.google.com:19302" }]
      });

      // Gắn toàn bộ track (video) trong stream vào kết nối WebRTC để gửi đi
      stream.getTracks().forEach((t) => pc.addTrack(t, stream));

      // Cập nhật chữ trạng thái mỗi khi WebRTC đổi trạng thái
      pc.onconnectionstatechange = () => {
        statusEl.textContent = pc.connectionState.toUpperCase();
        statusEl.style.color = pc.connectionState === "connected" ? "green" : "#b45309";
        add("[Publisher] State: " + pc.connectionState);
      };

      // Tạo SDP Offer và lưu làm mô tả cục bộ
      const offer = await pc.createOffer();
      await pc.setLocalDescription(offer);

      // Gửi SDP Offer lên Server Rust qua HTTP POST /publish
      const resp = await fetch("/publish", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(pc.localDescription)
      });

      // Nhận SDP Answer từ Rust và nạp vào PeerConnection -> bắt đầu truyền RTP
      const answer = await resp.json();
      await pc.setRemoteDescription(answer);
      add("[Publisher] Da ket noi & dang day RTP len Rust SFU!");
    }

    async function publishCanvas() {
      await publishStream(startFakeCanvasStream()); // Nút 1: phát từ Canvas
    }

    async function publishWebcam() {
      // Nút 2: xin quyền mở webcam thật của máy tính (chỉ lấy video, tắt audio)
      const stream = await navigator.mediaDevices.getUserMedia({ video: true, audio: false });
      await publishStream(stream);
    }
  </script>
</body>
</html>"##)
}

// / --- 4. HÀM MAIN KHỞI ĐỘNG SERVER ---
#[tokio::main]                                // Macro khởi tạo runtime bất đồng bộ Tokio
async fn main() {
    let app = Router::new()
        .route("/", get(index_page))          // GET /        -> trả trang HTML
        .route("/publish", post(handle_publish)); // POST /publish -> nhận SDP Offer từ Publisher

    // Mở cổng TCP 8100 trên máy local
    let listener = tokio::net::TcpListener::bind("127.0.0.1:8100")
        .await
        .unwrap();
    println!("webrtc-sfu dang chay tai http://127.0.0.1:8100");

    // Chạy HTTP server Axum phục vụ các request
    axum::serve(listener, app).await.unwrap();
}

// 4. Chạy và kiểm tra
// PowerShell


// cargo run
// Mở [http://127.0.0.1:8100](http://127.0.0.1:8100), bấm Phat Canvas (Gia lap Camera) (hoặc Phat Webcam that):

// Trên trình duyệt: trạng thái nhảy xanh CONNECTED và thấy video chạy.

// Trên PowerShell: thấy [SFU] Nhan duoc Track tu Publisher! và log [SFU] Da nhan 60, 120, 180... goi RTP tăng liên tục.
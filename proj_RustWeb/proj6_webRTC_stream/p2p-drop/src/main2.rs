// Sang Bước 2: Bắt tay WebRTC (RTCPeerConnection + RTCDataChannel) và Chat P2P trực tiếp.

// Phía Rust (Cargo.toml và logic WebSocket) không cần sửa gì — Signaling Server ở Bước 1 đã đủ sức chuyển tiếp toàn bộ gói tin SDP Offer / Answer và ICE Candidate. Ta chỉ nâng cấp phần giao diện index_page() trong src/main.rs để 2 tab trình duyệt tự bắt tay WebRTC.

use axum::{
    extract::{
        ws::{Message, WebSocket, WebSocketUpgrade},
        State,
    },
    response::{Html, IntoResponse},
    routing::get,
    Router,
};
use futures_util::{SinkExt, StreamExt}; // Dùng .split(), .next(), .send() trên WebSocket
use std::sync::{
    atomic::{AtomicUsize, Ordering}, // Cấp ID duy nhất cho mỗi tab kết nối vào phòng
    Arc,
};
use tokio::sync::broadcast; // Kênh phát sóng tin nhắn signaling tới các tab khác

struct SignalState {
    tx: broadcast::Sender<(usize, String)>,      // Gửi kèm (sender_id, payload) để lọc không dội ngược
    next_id: AtomicUsize,
}

async fn ws_handler(
    ws: WebSocketUpgrade,
    State(state): State<Arc<SignalState>>,
) -> impl IntoResponse {
    ws.on_upgrade(move |socket| handle_socket(socket, state))
}

async fn handle_socket(socket: WebSocket, state: Arc<SignalState>) {
    let my_id = state.next_id.fetch_add(1, Ordering::SeqCst);
    let mut rx = state.tx.subscribe();           // Đăng ký nhận tín hiệu từ các peer khác
    let (mut ws_tx, mut ws_rx) = socket.split(); // Tách WebSocket thành 2 nửa ghi/đọc độc lập

    println!("[Signaling] Peer #{my_id} da vao phong.");

    // Task nền: chuyển tiếp tin từ broadcast ra WebSocket (bỏ qua tin do chính my_id gửi)
    let send_task = tokio::spawn(async move {
        while let Ok((from_id, msg)) = rx.recv().await {
            if from_id != my_id {
                if ws_tx.send(Message::Text(msg.into())).await.is_err() {
                    break;
                }
            }
        }
    });

    // Vòng lặp chính: đọc tín hiệu từ tab này rồi phát sang các tab khác
    while let Some(Ok(msg)) = ws_rx.next().await {
        if let Message::Text(text) = msg {
            println!("[Signaling] Peer #{my_id} -> {}", text);
            let _ = state.tx.send((my_id, text.to_string()));
        }
    }

    send_task.abort();
    println!("[Signaling] Peer #{my_id} da roi phong.");
}

async fn index_page() -> Html<&'static str> {
    Html(r#"<!DOCTYPE html>
<html lang="vi">
<head><meta charset="UTF-8"><title>p2p-drop | Buoc 2: WebRTC P2P</title></head>
<body style="font-family:sans-serif;max-width:700px;margin:24px auto">
  <h2>p2p-drop — Buoc 2: WebRTC DataChannel (P2P Chat)</h2>
  <p>Mo 2 tab, bam <b>Ket noi P2P</b> o 1 tab bat ky. Khi da ket noi, thu tat server Rust (Ctrl+C) van chat binh thuong!</p>

  <div style="margin-bottom:10px">
    <button id="btnConnect" onclick="startCall()">Ket noi P2P</button>
    <span id="status" style="margin-left:10px;font-weight:bold;color:#b45309">Chua ket noi</span>
  </div>

  <div>
    <input id="msg" placeholder="Nhap tin nhan P2P..." style="padding:6px;width:360px" disabled />
    <button id="btnSend" onclick="sendP2P()" disabled>Gui P2P</button>
  </div>

  <pre id="log" style="background:#111;color:#0f0;padding:12px;height:320px;overflow:auto;margin-top:12px"></pre>

  <script>
    const log = document.getElementById("log");
    const statusEl = document.getElementById("status");
    const msgEl = document.getElementById("msg");
    const btnSend = document.getElementById("btnSend");
    const add = (t) => { log.textContent += t + "\n"; log.scrollTop = log.scrollHeight; };

    const ws = new WebSocket(`ws://${location.host}/ws`);
    let pc = null; // [M] Đối tượng quản lý kết nối WebRTC P2P
    let dc = null; // [M] Kênh truyền dữ liệu trực tiếp (DataChannel)

    ws.onopen = () => add("[WS] Da ket noi Signaling Server");
    ws.onclose = () => add("[WS] Signaling Server da ngat (P2P van song neu da ket noi!)");

    function createPeer() { // [M] Khởi tạo RTCPeerConnection + lắng nghe ICE Candidate
      pc = new RTCPeerConnection({
        iceServers: [{ urls: "stun:stun.l.google.com:19302" }] // [M] STUN miễn phí của Google để tìm đường đi mạng
      });

      pc.onicecandidate = (e) => { // [M] Mỗi khi tìm thấy địa chỉ mạng (ICE), gửi sang peer kia qua Signaling
        if (e.candidate) {
          ws.send(JSON.stringify({ type: "ice", candidate: e.candidate }));
        }
      };

      pc.ondatachannel = (e) => { // [M] Phía nhận (Answerer) tự động nhận DataChannel do phía gọi tạo ra
        setupDataChannel(e.channel);
      };
    }

    function setupDataChannel(channel) { // [M] Gắn sự kiện mở/đóng/nhận tin cho DataChannel
      dc = channel;
      dc.onopen = () => {
        statusEl.textContent = "DA KET NOI P2P!";
        statusEl.style.color = "green";
        msgEl.disabled = false;
        btnSend.disabled = false;
        add("[P2P] DataChannel da mo! Du lieu gio di thang giua 2 tab.");
      };
      dc.onclose = () => {
        statusEl.textContent = "Da ngat P2P";
        statusEl.style.color = "red";
        msgEl.disabled = true;
        btnSend.disabled = true;
      };
      dc.onmessage = (e) => add("[PEER P2P] " + e.data); // [M] Nhận tin nhắn đi thẳng không qua server
    }

    async function startCall() { // [M] Tab 1 bấm nút: tạo DataChannel + gửi SDP Offer
      createPeer();
      setupDataChannel(pc.createDataChannel("p2p-chat"));
      const offer = await pc.createOffer();
      await pc.setLocalDescription(offer);
      ws.send(JSON.stringify({ type: "offer", sdp: offer }));
      add("[Signaling] Da gui SDP Offer...");
    }

    ws.onmessage = async (e) => { // [M] Xử lý 3 loại tín hiệu bắt tay: offer, answer, ice
      const data = JSON.parse(e.data);

      if (data.type === "offer") { // [M] Tab 2 nhận Offer -> tạo Answer gửi ngược lại
        add("[Signaling] Nhan SDP Offer -> dang tao Answer...");
        createPeer();
        await pc.setRemoteDescription(data.sdp);
        const answer = await pc.createAnswer();
        await pc.setLocalDescription(answer);
        ws.send(JSON.stringify({ type: "answer", sdp: answer }));
      } else if (data.type === "answer") { // [M] Tab 1 nhận Answer -> hoàn tất trao đổi SDP
        add("[Signaling] Nhan SDP Answer!");
        await pc.setRemoteDescription(data.sdp);
      } else if (data.type === "ice" && pc) { // [M] Cả 2 bên nạp ICE Candidate của nhau để thông luồng
        await pc.addIceCandidate(data.candidate);
      }
    };

    function sendP2P() { // [M] Gửi tin thẳng qua DataChannel (không dùng WebSocket nữa)
      if (!dc || dc.readyState !== "open" || !msgEl.value) return;
      dc.send(msgEl.value);
      add("[BAN P2P] " + msgEl.value);
      msgEl.value = "";
    }
  </script>
</body>
</html>"#)
}

#[tokio::main]
async fn main() {
    let (tx, _) = broadcast::channel(32);
    let state = Arc::new(SignalState {
        tx,
        next_id: AtomicUsize::new(1),
    });

    let app = Router::new()
        .route("/", get(index_page))
        .route("/ws", get(ws_handler))
        .with_state(state);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:8098")
        .await
        .unwrap();
    println!("p2p-drop Signaling Server dang chay tai http://127.0.0.1:8098");
    axum::serve(listener, app).await.unwrap();
}

// 2. Chạy và kiểm tra sức mạnh P2P
// Tắt server cũ (Ctrl + C) rồi chạy lại:

// PowerShell


// cargo run
// Mở 2 tab trình duyệt tại [http://127.0.0.1:8098](http://127.0.0.1:8098).

// Ở Tab 1, bấm nút Ket noi P2P → cả 2 tab sẽ nhảy trạng thái xanh DA KET NOI P2P!.

// Thử nghiệm chứng minh 100% P2P: Bấm Ctrl + C tắt luôn server Rust ở cửa sổ PowerShell.

// Quay lại 2 tab trình duyệt và tiếp tục gõ tin nhắn bấm Gui P2P — tin nhắn vẫn bay qua lại tức thì dù server Rust đã tắt hẳn.

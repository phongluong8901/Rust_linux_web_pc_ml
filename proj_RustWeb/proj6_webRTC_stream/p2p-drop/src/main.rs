// Sang Bước 3 (bước cuối của p2p-drop): Gửi file P2P trực tiếp qua DataChannel.

// Cơ chế gửi file qua WebRTC DataChannel (giống Snapdrop/PairDrop):

// Cắt nhỏ 16KB (CHUNK_SIZE = 16384): WebRTC không cho bắn 1 cục file vài chục MB cùng lúc, nên ta cắt file thành từng mảnh 16KB (ArrayBuffer).

// Kiểm soát luồng (Backpressure): Kiểm tra dc.bufferedAmount — nếu bộ đệm gửi vượt quá 1MB thì tạm chờ sự kiện bufferedamountlow rồi mới bơm tiếp để không bị tràn RAM hoặc rớt kênh.

// Ghép file ở phía nhận: Gửi 1 gói JSON file-meta (tên, dung lượng) → nhận lần lượt các mảnh nhị phân → nhận gói file-end thì gom thành Blob và tự tạo link tải file.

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
<head><meta charset="UTF-8"><title>p2p-drop | Buoc 3: P2P File Drop</title></head>
<body style="font-family:sans-serif;max-width:720px;margin:24px auto">
  <h2>p2p-drop — Buoc 3: Gui File Truc Tiep P2P</h2>

  <div style="margin-bottom:12px">
    <button id="btnConnect" onclick="startCall()">Ket noi P2P</button>
    <span id="status" style="margin-left:10px;font-weight:bold;color:#b45309">Chua ket noi</span>
  </div>

  <!-- [M] Khu vực chọn và gửi file P2P -->
  <div style="padding:12px;border:1px solid #ccc;border-radius:6px;margin-bottom:12px">
    <input type="file" id="fileInput" disabled />
    <button id="btnSendFile" onclick="sendFile()" disabled>Gui File P2P</button>
    <div style="margin-top:8px">
      <progress id="progress" value="0" max="100" style="width:100%;height:18px"></progress>
      <div id="progressText" style="font-size:13px;color:#333">San sang</div>
    </div>
    <div id="downloads" style="margin-top:8px"></div>
  </div>

  <pre id="log" style="background:#111;color:#0f0;padding:12px;height:260px;overflow:auto"></pre>

  <script>
    const CHUNK_SIZE = 16 * 1024; // [M] Kích thước mỗi mảnh file: 16KB (mức an toàn chuẩn WebRTC)
    const MAX_BUFFER = 1024 * 1024; // [M] Ngưỡng đệm 1MB để kiểm soát backpressure

    const log = document.getElementById("log");
    const statusEl = document.getElementById("status");
    const fileInput = document.getElementById("fileInput");
    const btnSendFile = document.getElementById("btnSendFile");
    const progressEl = document.getElementById("progress");
    const progressText = document.getElementById("progressText");
    const downloadsEl = document.getElementById("downloads");
    const add = (t) => { log.textContent += t + "\n"; log.scrollTop = log.scrollHeight; };

    const ws = new WebSocket(`ws://${location.host}/ws`);
    let pc = null;
    let dc = null;

    // [M] Biến tạm phía nhận để gom các mảnh file
    let recvMeta = null;
    let recvChunks = [];
    let recvBytes = 0;

    ws.onopen = () => add("[WS] Da ket noi Signaling Server");

    function createPeer() {
      pc = new RTCPeerConnection({
        iceServers: [{ urls: "stun:stun.l.google.com:19302" }]
      });
      pc.onicecandidate = (e) => {
        if (e.candidate) ws.send(JSON.stringify({ type: "ice", candidate: e.candidate }));
      };
      pc.ondatachannel = (e) => setupDataChannel(e.channel);
    }

    function setupDataChannel(channel) {
      dc = channel;
      dc.binaryType = "arraybuffer"; // [M] Bắt buộc đặt arraybuffer để nhận dữ liệu nhị phân (file chunk)
      dc.bufferedAmountLowThreshold = 256 * 1024; // [M] Báo hiệu khi bộ đệm gửi tụt xuống dưới 256KB

      dc.onopen = () => {
        statusEl.textContent = "DA KET NOI P2P!";
        statusEl.style.color = "green";
        fileInput.disabled = false;
        btnSendFile.disabled = false;
        add("[P2P] DataChannel da mo! San sang gui/nhan file.");
      };
      dc.onclose = () => {
        statusEl.textContent = "Da ngat P2P";
        statusEl.style.color = "red";
        fileInput.disabled = true;
        btnSendFile.disabled = true;
      };
      dc.onmessage = handleP2PMessage; // [M] Tách hàm xử lý cả JSON điều khiển lẫn mảnh file nhị phân
    }

    function handleP2PMessage(e) { // [M] Phân biệt gói JSON điều khiển (string) và gói dữ liệu file (ArrayBuffer)
      if (typeof e.data === "string") {
        const msg = JSON.parse(e.data);
        if (msg.type === "file-meta") { // [M] Bắt đầu nhận 1 file mới
          recvMeta = msg;
          recvChunks = [];
          recvBytes = 0;
          progressEl.value = 0;
          add(`[NHAN] Bat dau nhan file: ${msg.name} (${(msg.size / 1024).toFixed(1)} KB)`);
        } else if (msg.type === "file-end" && recvMeta) { // [M] Ghép các mảnh thành Blob và tạo link tải
          const blob = new Blob(recvChunks);
          const url = URL.createObjectURL(blob);
          const a = document.createElement("a");
          a.href = url;
          a.download = recvMeta.name;
          a.textContent = `Tai xuong: ${recvMeta.name} (${(recvMeta.size / 1024).toFixed(1)} KB)`;
          a.style.display = "block";
          downloadsEl.prepend(a);
          a.click(); // [M] Tự động tải file xuống máy
          add(`[NHAN] Hoan tat file: ${recvMeta.name}`);
          recvMeta = null;
          recvChunks = [];
        }
      } else { // [M] Nhận từng mảnh ArrayBuffer
        recvChunks.push(e.data);
        recvBytes += e.data.byteLength;
        if (recvMeta && recvMeta.size > 0) {
          const pct = Math.min(100, Math.round((recvBytes / recvMeta.size) * 100));
          progressEl.value = pct;
          progressText.textContent = `Dang nhan ${recvMeta.name}: ${pct}%`;
        }
      }
    }

    async function sendFile() { // [M] Đọc file theo từng lát cắt 16KB và bơm qua DataChannel
      const file = fileInput.files[0];
      if (!file || !dc || dc.readyState !== "open") return;

      btnSendFile.disabled = true;
      dc.send(JSON.stringify({ type: "file-meta", name: file.name, size: file.size })); // [M] Gửi thông tin file trước
      add(`[GUI] Bat dau gui: ${file.name} (${(file.size / 1024).toFixed(1)} KB)`);

      let offset = 0;
      while (offset < file.size) {
        if (dc.bufferedAmount > MAX_BUFFER) { // [M] Nếu bộ đệm đầy -> chờ xả bớt rồi mới gửi tiếp
          await new Promise((resolve) => {
            dc.onbufferedamountlow = () => { dc.onbufferedamountlow = null; resolve(); };
          });
        }

        const slice = file.slice(offset, offset + CHUNK_SIZE);
        const buf = await slice.arrayBuffer();
        dc.send(buf); // [M] Bắn thẳng mảnh nhị phân P2P
        offset += buf.byteLength;

        const pct = Math.min(100, Math.round((offset / file.size) * 100));
        progressEl.value = pct;
        progressText.textContent = `Dang gui ${file.name}: ${pct}%`;
      }

      dc.send(JSON.stringify({ type: "file-end" })); // [M] Báo hiệu kết thúc file
      add(`[GUI] Da gui xong: ${file.name}`);
      btnSendFile.disabled = false;
    }

    async function startCall() {
      createPeer();
      setupDataChannel(pc.createDataChannel("p2p-file"));
      const offer = await pc.createOffer();
      await pc.setLocalDescription(offer);
      ws.send(JSON.stringify({ type: "offer", sdp: offer }));
      add("[Signaling] Da gui SDP Offer...");
    }

    ws.onmessage = async (e) => {
      const data = JSON.parse(e.data);
      if (data.type === "offer") {
        createPeer();
        await pc.setRemoteDescription(data.sdp);
        const answer = await pc.createAnswer();
        await pc.setLocalDescription(answer);
        ws.send(JSON.stringify({ type: "answer", sdp: answer }));
      } else if (data.type === "answer") {
        await pc.setRemoteDescription(data.sdp);
      } else if (data.type === "ice" && pc) {
        await pc.addIceCandidate(data.candidate);
      }
    };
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


// 2. Chạy và kiểm tra
// Tắt server cũ (Ctrl + C) rồi chạy lại:

// PowerShell


// cargo run
// Mở 2 tab trình duyệt tại [http://127.0.0.1:8098](http://127.0.0.1:8098).

// Bấm Ket noi P2P ở Tab 1 → đợi trạng thái xanh DA KET NOI P2P!.

// Chọn bất kỳ file ảnh / PDF / zip nào (vài MB) ở Tab 1 rồi bấm Gui File P2P.

// Quan sát thanh tiến độ chạy đồng bộ ở cả 2 tab — vừa chạm 100%, Tab 2 sẽ tự tải file xuống (dữ liệu đi thẳng P2P, server Rust không chạm vào 1 byte nào của file).

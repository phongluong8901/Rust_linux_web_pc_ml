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
<head><meta charset="UTF-8"><title>p2p-drop | Buoc 1: Signaling</title></head>
<body style="font-family:sans-serif;max-width:680px;margin:24px auto">
  <h2>p2p-drop — Buoc 1: Test Signaling Server</h2>
  <p>Mo 2 tab trinh duyet cung dia chi nay roi bam gui thu:</p>
  <input id="msg" placeholder="Nhap tin hieu..." style="padding:6px;width:300px" />
  <button onclick="sendSig()">Gui Signaling</button>
  <pre id="log" style="background:#111;color:#0f0;padding:12px;height:300px;overflow:auto;margin-top:12px"></pre>
  <script>
    const log = document.getElementById("log");
    const add = (t) => { log.textContent += t + "\n"; log.scrollTop = log.scrollHeight; };
    const ws = new WebSocket(`ws://${location.host}/ws`);
    ws.onopen = () => add("[WS] Da ket noi Signaling Server");
    ws.onmessage = (e) => add("[NHAN TU PEER KHAC] " + e.data);
    function sendSig() {
      const el = document.getElementById("msg");
      if (!el.value) return;
      ws.send(JSON.stringify({ type: "test", text: el.value }));
      add("[DA GUI] " + el.value);
      el.value = "";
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

// 4. Chạy và kiểm tra
// PowerShell


// cargo run
// Mở 2 tab trình duyệt tại [http://127.0.0.1:8098](http://127.0.0.1:8098), gõ tin nhắn ở Tab 1 rồi bấm Gui Signaling — Tab 2 sẽ nhận được ngay lập tức còn Tab 1 không bị dội ngược.

// Chạy lên xanh báo mình để sang Bước 2: Bắt tay WebRTC (RTCPeerConnection + RTCDataChannel) và chat P2P trực tiếp nhé!

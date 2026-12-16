// Sang Bước 3 (bước cuối của realtime-pubsub-hub): tích hợp WebSocket Client CLI (tokio-tungstenite) để mô phỏng đồng thời Fast Client, Slow Client (mạng nghẽn/đọc chậm) và Burst Publisher (bắn dồn dập 40 tin), qua đó kiểm chứng cơ chế Non-blocking Broadcast và xử lý Backpressure (cảnh báo Lagged và tự động ngắt client quá chậm để bảo vệ toàn Hub).

use axum::{
    extract::{
        ws::{Message, WebSocket, WebSocketUpgrade},
        Query, State,
    },
    response::{
        sse::{Event, KeepAlive, Sse},
        Html, IntoResponse,
    },
    routing::{get, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    convert::Infallible,
    env,
    error::Error,
    sync::Arc,
    time::Duration, // [M] Biểu diễn thời gian trễ giả lập mạng chậm và nhịp bắn tin burst
};
use tokio::{
    sync::{broadcast, RwLock},
    time::sleep, // [M] Hàm ngủ bất đồng bộ mô phỏng độ trễ đường truyền của Slow Client
};
use tokio_stream::{
    wrappers::{errors::BroadcastStreamRecvError, BroadcastStream},
    Stream, StreamExt,
};
use tokio_tungstenite::{connect_async, tungstenite::protocol::Message as WsClientMsg}; // [M] Kết nối WebSocket Client và kiểu khung tin nhắn phía Client

const CHANNEL_CAPACITY: usize = 16;
const MAX_LAG_STRIKES: u8 = 2; // [M] Ngưỡng chịu đựng tối đa: nếu client bị tràn hàng đợi 2 lần sẽ bị ngắt để giải phóng tài nguyên

struct AppState {
    rooms: RwLock<HashMap<String, broadcast::Sender<String>>>,
}

impl AppState {
    fn new() -> Self {
        Self {
            rooms: RwLock::new(HashMap::new()),
        }
    }

    async fn get_or_create_room(&self, room: &str) -> broadcast::Sender<String> {
        if let Some(tx) = self.rooms.read().await.get(room) {
            return tx.clone();
        }
        let mut rooms = self.rooms.write().await;
        rooms
            .entry(room.to_string())
            .or_insert_with(|| {
                println!("[ROOM] Tao phong moi: '{room}'");
                broadcast::channel::<String>(CHANNEL_CAPACITY).0
            })
            .clone()
    }
}

#[derive(Deserialize)]
struct SubParams {
    room: Option<String>,
    user: Option<String>,
    lag_ms: Option<u64>, // [M] Tham số tùy chọn mô phỏng độ trễ đẩy gói xuống client (ms) để test backpressure
}

#[derive(Deserialize)]
struct PublishPayload {
    room: Option<String>,
    sender: String,
    message: String,
}

#[derive(Serialize)]
struct PublishResponse {
    status: &'static str,
    receivers: usize,
}

#[derive(Serialize)]
struct HubEvent {
    room: String,
    sender: String,
    message: String,
}

async fn index_page() -> Html<&'static str> {
    Html(
        r#"<!DOCTYPE html>
<html lang="vi">
<head><meta charset="utf-8"><title>Realtime PubSub Hub (WS + SSE Multi-Room)</title></head>
<body style="font-family: monospace; background: #111; color: #eee; padding: 20px;">
  <h2>Realtime PubSub Hub - WebSocket &amp; SSE Multi-Room</h2>
  <div>
    Room: <input id="room" value="general" size="12" />
    User: <input id="user" value="BrowserUser" size="14" />
    <button onclick="connectRoom()">Ket noi Room</button>
  </div>
  <div style="margin-top: 10px;">
    <input id="msg" placeholder="Nhap tin nhan gui qua WebSocket..." size="42" />
    <button onclick="sendWs()">Gui WebSocket</button>
  </div>
  <div style="display: flex; gap: 16px; margin-top: 15px;">
    <div style="flex: 1;">
      <h4>WebSocket (2 chieu)</h4>
      <pre id="wsLog" style="background: #1e1e1e; padding: 12px; height: 280px; overflow-y: auto;"></pre>
    </div>
    <div style="flex: 1;">
      <h4>SSE Stream (1 chieu)</h4>
      <pre id="sseLog" style="background: #1e1e1e; padding: 12px; height: 280px; overflow-y: auto;"></pre>
    </div>
  </div>
  <script>
    let ws = null, es = null;
    const wsLog = document.getElementById('wsLog');
    const sseLog = document.getElementById('sseLog');
    function connectRoom() {
      if (ws) ws.close();
      if (es) es.close();
      wsLog.textContent = ''; sseLog.textContent = '';
      const room = encodeURIComponent(document.getElementById('room').value);
      const user = encodeURIComponent(document.getElementById('user').value);
      ws = new WebSocket(`ws://${location.host}/ws?room=${room}&user=${user}`);
      ws.onmessage = e => { wsLog.textContent += e.data + '\n'; };
      es = new EventSource(`/sse?room=${room}&user=${user}-sse`);
      es.addEventListener('message', e => { sseLog.textContent += e.data + '\n'; });
      es.addEventListener('warning', e => { sseLog.textContent += '[WARN] ' + e.data + '\n'; });
    }
    function sendWs() {
      const input = document.getElementById('msg');
      if (ws && ws.readyState === WebSocket.OPEN && input.value) {
        ws.send(input.value);
        input.value = '';
      }
    }
    connectRoom();
  </script>
</body>
</html>"#,
    )
}

async fn sse_handler(
    State(state): State<Arc<AppState>>,
    Query(params): Query<SubParams>,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let room = params.room.unwrap_or_else(|| "general".to_string());
    let user = params.user.unwrap_or_else(|| "anon".to_string());
    let tx = state.get_or_create_room(&room).await;
    let rx = tx.subscribe();
    println!("[SSE] Client '{user}' vao phong '{room}' (Tong nguoi nghe: {})", tx.receiver_count());

    let stream = BroadcastStream::new(rx).filter_map(move |res| match res {
        Ok(json_msg) => Some(Ok(Event::default().event("message").data(json_msg))),
        Err(BroadcastStreamRecvError::Lagged(skipped)) => {
            let warn = format!("Client '{user}' o phong '{room}' doc cham, bo lo {skipped} su kien!");
            Some(Ok(Event::default().event("warning").data(warn)))
        }
    });

    Sse::new(stream).keep_alive(KeepAlive::default())
}

async fn ws_handler(
    ws: WebSocketUpgrade,
    State(state): State<Arc<AppState>>,
    Query(params): Query<SubParams>,
) -> impl IntoResponse {
    let room = params.room.unwrap_or_else(|| "general".to_string());
    let user = params.user.unwrap_or_else(|| "anon".to_string());
    let lag_ms = params.lag_ms.unwrap_or(0); // [M] Lấy độ trễ giả lập từ URL (mặc định 0ms = tốc độ tối đa)
    ws.on_upgrade(move |socket| handle_socket(socket, state, room, user, lag_ms)) // [M] Truyền lag_ms vào vòng lặp xử lý socket
}

async fn handle_socket(
    mut socket: WebSocket,
    state: Arc<AppState>,
    room: String,
    user: String,
    lag_ms: u64, // [M] Độ trễ mỗi lần đẩy gói xuống client này (0ms = bình thường, >0ms = giả lập mạng nghẽn)
) {
    let tx = state.get_or_create_room(&room).await;
    let mut rx = tx.subscribe();
    let mut lag_strikes: u8 = 0; // [M] Đếm số lần client này bị tràn hàng đợi broadcast
    println!(
        "[WS] '{user}' tham gia phong '{room}' (lag_ms={lag_ms}, Tong nguoi nghe: {})", // [M] In kèm thông số lag_ms
        tx.receiver_count()
    );

    let join_evt = HubEvent {
        room: room.clone(),
        sender: "System".to_string(),
        message: format!("'{user}' da tham gia phong"),
    };
    let _ = tx.send(serde_json::to_string(&join_evt).unwrap_or_default());

    loop {
        tokio::select! {
            incoming = socket.recv() => {
                match incoming {
                    Some(Ok(Message::Text(text))) => {
                        let evt = HubEvent {
                            room: room.clone(),
                            sender: user.clone(),
                            message: text,
                        };
                        let receivers = tx.send(serde_json::to_string(&evt).unwrap_or_default()).unwrap_or(0);
                        println!("[WS -> ROOM '{room}' | {receivers} recv] {user}: {}", evt.message);
                    }
                    Some(Ok(Message::Close(_))) | None => break,
                    Some(Err(e)) => {
                        eprintln!("[WS ERR] Loi tu '{user}': {e}");
                        break;
                    }
                    _ => {}
                }
            }
            broadcast_res = rx.recv() => {
                match broadcast_res {
                    Ok(json_msg) => {
                        if socket.send(Message::Text(json_msg)).await.is_err() {
                            break;
                        }
                        if lag_ms > 0 { // [M] Nếu là Slow Client, giả lập đường truyền chậm khiến vòng lặp đọc rx bị trễ
                            sleep(Duration::from_millis(lag_ms)).await; // [M]
                        } // [M]
                    }
                    Err(broadcast::error::RecvError::Lagged(skipped)) => {
                        lag_strikes += 1; // [M] Tăng số lần vi phạm backpressure
                        println!( // [M] Log cảnh báo trên Server khi phát hiện client tụt lại phía sau
                            "[BACKPRESSURE] '{user}' o phong '{room}' bo lo {skipped} tin (Lan {lag_strikes}/{MAX_LAG_STRIKES})"
                        );
                        let warn_evt = HubEvent {
                            room: room.clone(),
                            sender: "System".to_string(),
                            message: format!("Canh bao backpressure: bo lo {skipped} tin (Lan {lag_strikes}/{MAX_LAG_STRIKES})"), // [M]
                        };
                        let _ = socket.send(Message::Text(serde_json::to_string(&warn_evt).unwrap_or_default())).await; // [M]

                        if lag_strikes >= MAX_LAG_STRIKES { // [M] Nếu vượt quá ngưỡng chịu đựng -> chủ động ngắt kết nối Slow Client
                            println!("[BACKPRESSURE] Ngat ket noi '{user}' do doc qua cham!"); // [M]
                            let _ = socket.send(Message::Close(None)).await; // [M] Gửi khung Close WebSocket chuẩn
                            break; // [M] Thoát vòng lặp, thu hồi Receiver khỏi phòng
                        } // [M]
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        }
    }

    println!("[WS] '{user}' roi phong '{room}'");
    let leave_evt = HubEvent {
        room,
        sender: "System".to_string(),
        message: format!("'{user}' da roi phong"),
    };
    let _ = tx.send(serde_json::to_string(&leave_evt).unwrap_or_default());
}

async fn publish_handler(
    State(state): State<Arc<AppState>>,
    Json(payload): Json<PublishPayload>,
) -> impl IntoResponse {
    let room = payload.room.unwrap_or_else(|| "general".to_string());
    let tx = state.get_or_create_room(&room).await;
    let event = HubEvent {
        room: room.clone(),
        sender: payload.sender,
        message: payload.message,
    };
    let serialized = serde_json::to_string(&event).unwrap_or_default();

    let receivers = tx.send(serialized).unwrap_or(0);
    println!("[PUBLISH -> ROOM '{room}'] Phat tin toi {receivers} client: {}", event.message);

    Json(PublishResponse {
        status: "ok",
        receivers,
    })
}

// [M] Chế độ Client CLI (Fast hoặc Slow) dùng tokio-tungstenite lắng nghe tin nhắn trong 1 phòng
async fn run_ws_listener(url: &str, label: &str) -> Result<(), Box<dyn Error>> {
    use futures_util::StreamExt as _; // [M] Import ẩn danh để dùng được .split() trên WebSocketStream mà không trùng tên trait

    println!("[{label}] Dang ket noi toi {url}...");
    let (ws_stream, _) = connect_async(url).await?;
    println!("[{label}] Da ket noi thanh cong! Dang cho nhan tin...\n");

    let (_write, mut read) = ws_stream.split();
    let mut received_count = 0_u32;

    // [M] Gọi rõ futures_util::StreamExt::next(&mut read) để tránh xung đột với tokio_stream::StreamExt::next
    while let Some(msg) = futures_util::StreamExt::next(&mut read).await { // [M]
        match msg? {
            WsClientMsg::Text(text) => {
                received_count += 1;
                println!("[{label} #{received_count}] {text}");
            }
            WsClientMsg::Close(_) => {
                println!("\n[{label}] Server da dong ket noi! Tong tin nhan duoc: {received_count}");
                break;
            }
            _ => {}
        }
    }

    Ok(())
}

// [M] Chế độ Burst Publisher bắn dồn dập N tin nhắn liên tiếp để test khả năng phát không chặn và backpressure
async fn run_burst_publisher(url: &str, count: u32) -> Result<(), Box<dyn Error>> {
    use futures_util::{SinkExt, StreamExt as _}; // [M] Import cả SinkExt (.send()) và StreamExt (.split()) cho WebSocketStream

    println!("[BURST] Ket noi toi {url} de ban {count} tin lien tiep...");
    let (ws_stream, _) = connect_async(url).await?;
    let (mut write, _read) = ws_stream.split(); // [M] Tách đầu ghi nhờ trait futures_util::StreamExt

    for i in 1..=count {
        let payload = format!("Burst event #{i}/{count}");
        write.send(WsClientMsg::Text(payload.into())).await?;
    }

    write.send(WsClientMsg::Close(None)).await?;
    println!("[BURST] Da ban xong {count} tin nhan trong tich tac!");
    Ok(())
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = env::args().skip(1).collect(); // [M] Gom tham số dòng lệnh để điều hướng server / fast / slow / burst
    let mode = args.first().map(String::as_str).unwrap_or("server"); // [M] Mặc định chạy server nếu không truyền tham số

    match mode { // [M]
        "server" => { // [M] Khởi chạy PubSub Hub Server
            let addr = args.get(1).map(String::as_str).unwrap_or("127.0.0.1:18082"); // [M]
            let state = Arc::new(AppState::new());
            let app = Router::new()
                .route("/", get(index_page))
                .route("/sse", get(sse_handler))
                .route("/ws", get(ws_handler))
                .route("/publish", post(publish_handler))
                .with_state(state);

            let listener = tokio::net::TcpListener::bind(addr).await?;
            println!("[PUBSUB HUB] Dang chay tai http://{addr}");
            axum::serve(listener, app).await?;
        }
        "fast" => { // [M] Chạy Fast Client (lag_ms=0): nhận trọn vẹn 100% tin nhắn
            let room = args.get(1).map(String::as_str).unwrap_or("rust"); // [M]
            let url = format!("ws://127.0.0.1:18082/ws?room={room}&user=FastClient&lag_ms=0"); // [M]
            run_ws_listener(&url, "FAST").await?; // [M]
        }
        "slow" => { // [M] Chạy Slow Client (lag_ms=150): giả lập mạng nghẽn 150ms/gói để kích hoạt backpressure
            let room = args.get(1).map(String::as_str).unwrap_or("rust"); // [M]
            let url = format!("ws://127.0.0.1:18082/ws?room={room}&user=SlowClient&lag_ms=150"); // [M]
            run_ws_listener(&url, "SLOW").await?; // [M]
        }
        "burst" => { // [M] Bắn dồn dập 40 tin nhắn vào phòng để kiểm tra Non-blocking Broadcast
            let room = args.get(1).map(String::as_str).unwrap_or("rust"); // [M]
            let count: u32 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(40); // [M]
            let url = format!("ws://127.0.0.1:18082/ws?room={room}&user=BurstBot"); // [M]
            run_burst_publisher(&url, count).await?; // [M]
        }
        _ => { // [M] In hướng dẫn các chế độ chạy CLI
            println!("Cach dung:");
            println!("  1) Chay Hub       : cargo run -- server [127.0.0.1:18082]");
            println!("  2) Fast Client    : cargo run -- fast [room]");
            println!("  3) Slow Client    : cargo run -- slow [room]");
            println!("  4) Burst 40 tin   : cargo run -- burst [room] [40]");
        }
    }

    Ok(())
}

// 3. Chạy kịch bản kiểm chứng Backpressure trên 4 cửa sổ PowerShell
// Terminal 1 (Khởi động Hub):
// cargo run -- server
// Terminal 2 (Mở Fast Client ở phòng rust):
// cargo run -- fast rust
// Terminal 3 (Mở Slow Client ở phòng rust):
// cargo run -- slow rust
// Terminal 4 (Bắn dồn dập 40 tin vào phòng rust):
// cargo run -- burst rust 40
// Kết quả quan sát được:
// Burst Bot hoàn thành ngay lập tức trong vài mili-giây (không bao giờ bị chặn bởi Slow Client).
// Fast Client nhận đủ trọn vẹn toàn bộ 40 tin nhắn.
// Slow Client nhận cảnh báo Canh bao backpressure: bo lo ... tin, chạm ngưỡng 2 lần và bị Hub chủ động ngắt kết nối gọn gàng.
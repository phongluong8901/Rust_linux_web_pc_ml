// Sang Bước 2 của realtime-pubsub-hub: bổ sung WebSocket 2 chiều (GET /ws) và quản lý đa phòng (Multi-Room) bằng RwLock<HashMap<String, broadcast::Sender<String>>>. Tin nhắn gửi từ WebSocket trong phòng nào sẽ tự động đồng bộ sang tất cả client WebSocket và SSE đang ở cùng phòng đó, đồng thời cô lập hoàn toàn với các phòng khác.

use axum::{
    extract::{
        ws::{Message, WebSocket, WebSocketUpgrade}, // [M] Các kiểu xử lý nâng cấp và truyền nhận khung tin WebSocket 2 chiều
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
use std::{collections::HashMap, convert::Infallible, env, error::Error, sync::Arc}; // [M] Thêm HashMap để ánh xạ tên phòng -> kênh broadcast
use tokio::sync::{broadcast, RwLock}; // [M] Thêm RwLock cho phép nhiều luồng đọc danh sách phòng đồng thời, chỉ khóa ghi khi tạo phòng mới
use tokio_stream::{
    wrappers::{errors::BroadcastStreamRecvError, BroadcastStream},
    Stream, StreamExt,
};

const CHANNEL_CAPACITY: usize = 16;

// Trạng thái dùng chung cho toàn bộ các handler trong axum
struct AppState {
    rooms: RwLock<HashMap<String, broadcast::Sender<String>>>, // [M] Quản lý nhiều phòng độc lập (Multi-Room) thay vì 1 kênh chung duy nhất
}

impl AppState { // [M] Các phương thức tiện ích thao tác an toàn trên danh sách phòng
    fn new() -> Self { // [M]
        Self { // [M]
            rooms: RwLock::new(HashMap::new()), // [M] Khởi tạo bảng quản lý phòng rỗng
        } // [M]
    } // [M]

    // [M] Lấy kênh phát sóng của phòng theo tên; tự động tạo phòng mới nếu chưa tồn tại
    async fn get_or_create_room(&self, room: &str) -> broadcast::Sender<String> { // [M]
        if let Some(tx) = self.rooms.read().await.get(room) { // [M] Ưu tiên dùng Read Lock để đọc nhanh không chặn các luồng khác
            return tx.clone(); // [M] Clone Sender rất nhẹ (chỉ tăng bộ đếm tham chiếu)
        } // [M]
        let mut rooms = self.rooms.write().await; // [M] Chuyển sang Write Lock khi cần khởi tạo phòng mới
        rooms // [M]
            .entry(room.to_string()) // [M] Kiểm tra lại lần nữa phòng trường hợp task khác vừa tạo ngay trước đó
            .or_insert_with(|| { // [M] Khởi tạo kênh broadcast riêng cho phòng này
                println!("[ROOM] Tao phong moi: '{room}'"); // [M]
                broadcast::channel::<String>(CHANNEL_CAPACITY).0 // [M] Lưu đầu phát Sender vào map
            }) // [M]
            .clone() // [M]
    } // [M]
} // [M]

// Tham số query trên URL khi client kết nối SSE hoặc WebSocket (vd: /ws?room=rust&user=phong)
#[derive(Deserialize)]
struct SubParams {
    room: Option<String>, // [M] Tên phòng muốn tham gia (mặc định là "general")
    user: Option<String>,
}

// Dữ liệu JSON đầu vào khi gọi POST /publish
#[derive(Deserialize)]
struct PublishPayload {
    room: Option<String>, // [M] Phòng đích cần phát tin (mặc định là "general")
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
    room: String, // [M] Gắn kèm tên phòng vào mỗi sự kiện phát ra để client nhận biết
    sender: String,
    message: String,
}

// Trang HTML giao diện test đồng thời cả WebSocket (2 chiều) và SSE (1 chiều) theo từng Room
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
</html>"#, // [M] Cập nhật giao diện HTML cho phép chọn Room và quan sát song song luồng WebSocket + SSE
    )
}

// Handler xử lý kết nối SSE 1 chiều theo từng phòng tại GET /sse
async fn sse_handler(
    State(state): State<Arc<AppState>>,
    Query(params): Query<SubParams>,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let room = params.room.unwrap_or_else(|| "general".to_string()); // [M] Lấy tên phòng từ query URL
    let user = params.user.unwrap_or_else(|| "anon".to_string());
    let tx = state.get_or_create_room(&room).await; // [M] Lấy hoặc tạo kênh broadcast riêng của phòng này
    let rx = tx.subscribe(); // [M] Đăng ký nhận sự kiện chỉ trong phòng đã chọn
    println!("[SSE] Client '{user}' vao phong '{room}' (Tong nguoi nghe: {})", tx.receiver_count()); // [M]

    let stream = BroadcastStream::new(rx).filter_map(move |res| match res {
        Ok(json_msg) => Some(Ok(Event::default().event("message").data(json_msg))),
        Err(BroadcastStreamRecvError::Lagged(skipped)) => {
            let warn = format!("Client '{user}' o phong '{room}' doc cham, bo lo {skipped} su kien!"); // [M]
            Some(Ok(Event::default().event("warning").data(warn)))
        }
    });

    Sse::new(stream).keep_alive(KeepAlive::default())
}

// [M] Handler nâng cấp kết nối HTTP GET /ws thành WebSocket 2 chiều theo phòng
async fn ws_handler( // [M]
    ws: WebSocketUpgrade, // [M] Extractor tiếp nhận yêu cầu nâng cấp giao thức WebSocket
    State(state): State<Arc<AppState>>, // [M] Lấy trạng thái quản lý phòng
    Query(params): Query<SubParams>, // [M] Đọc tham số ?room=...&user=...
) -> impl IntoResponse { // [M]
    let room = params.room.unwrap_or_else(|| "general".to_string()); // [M]
    let user = params.user.unwrap_or_else(|| "anon".to_string()); // [M]
    ws.on_upgrade(move |socket| handle_socket(socket, state, room, user)) // [M] Chuyển giao socket cho vòng lặp xử lý 2 chiều
} // [M]

// [M] Vòng lặp xử lý song công cho 1 kết nối WebSocket: vừa nhận tin từ client, vừa đẩy tin từ phòng xuống
async fn handle_socket(mut socket: WebSocket, state: Arc<AppState>, room: String, user: String) { // [M]
    let tx = state.get_or_create_room(&room).await; // [M] Lấy kênh phát sóng của phòng
    let mut rx = tx.subscribe(); // [M] Tạo đầu nhận sự kiện trong phòng
    println!("[WS] '{user}' tham gia phong '{room}' (Tong nguoi nghe: {})", tx.receiver_count()); // [M]

    let join_evt = HubEvent { // [M] Tạo sự kiện thông báo có người mới vào phòng
        room: room.clone(), // [M]
        sender: "System".to_string(), // [M]
        message: format!("'{user}' da tham gia phong"), // [M]
    }; // [M]
    let _ = tx.send(serde_json::to_string(&join_evt).unwrap_or_default()); // [M] Phát thông báo tới tất cả client trong phòng

    loop { // [M] Lắng nghe đồng thời chiều đến từ WebSocket và chiều phát ra từ kênh broadcast của phòng
        tokio::select! { // [M] Nhánh nào có dữ liệu sẵn sàng trước sẽ chạy trước
            incoming = socket.recv() => { // [M] Nhánh 1: Đọc khung tin client gửi lên qua WebSocket
                match incoming { // [M]
                    Some(Ok(Message::Text(text))) => { // [M] Nhận tin nhắn văn bản từ client
                        let evt = HubEvent { // [M] Đóng gói thành sự kiện chuẩn của phòng
                            room: room.clone(), // [M]
                            sender: user.clone(), // [M]
                            message: text, // [M]
                        }; // [M]
                        let receivers = tx.send(serde_json::to_string(&evt).unwrap_or_default()).unwrap_or(0); // [M] Phát tới toàn bộ client WS và SSE cùng phòng
                        println!("[WS -> ROOM '{room}' | {receivers} recv] {user}: {}", evt.message); // [M]
                    } // [M]
                    Some(Ok(Message::Close(_))) | None => break, // [M] Client ngắt kết nối WebSocket
                    Some(Err(e)) => { // [M] Lỗi đọc socket
                        eprintln!("[WS ERR] Loi tu '{user}': {e}"); // [M]
                        break; // [M]
                    } // [M]
                    _ => {} // [M] Bỏ qua các khung điều khiển Ping/Pong/Binary
                } // [M]
            } // [M]
            broadcast_res = rx.recv() => { // [M] Nhánh 2: Nhận sự kiện mới trong phòng để đẩy xuống WebSocket client
                match broadcast_res { // [M]
                    Ok(json_msg) => { // [M] Gửi sự kiện dạng text xuống client
                        if socket.send(Message::Text(json_msg)).await.is_err() { // [M] Thoát nếu client đã rớt mạng
                            break; // [M]
                        } // [M]
                    } // [M]
                    Err(broadcast::error::RecvError::Lagged(skipped)) => { // [M] Client WS đọc chậm làm tràn hàng đợi 16 tin
                        let warn_evt = HubEvent { // [M] Tạo sự kiện cảnh báo mất gói do đọc chậm
                            room: room.clone(), // [M]
                            sender: "System".to_string(), // [M]
                            message: format!("Canh bao: ban da bo lo {skipped} tin do doc cham!"), // [M]
                        }; // [M]
                        if socket.send(Message::Text(serde_json::to_string(&warn_evt).unwrap_or_default())).await.is_err() { // [M]
                            break; // [M]
                        } // [M]
                    } // [M]
                    Err(broadcast::error::RecvError::Closed) => break, // [M] Kênh phòng đã đóng
                } // [M]
            } // [M]
        } // [M]
    } // [M]

    println!("[WS] '{user}' roi phong '{room}'"); // [M] Ghi log khi client thoát khỏi phòng
    let leave_evt = HubEvent { // [M] Tạo sự kiện thông báo rời phòng
        room, // [M]
        sender: "System".to_string(), // [M]
        message: format!("'{user}' da roi phong"), // [M]
    }; // [M]
    let _ = tx.send(serde_json::to_string(&leave_evt).unwrap_or_default()); // [M] Phát thông báo cho các thành viên còn lại
} // [M]

// Handler nhận tin nhắn qua HTTP POST /publish và phát đúng vào phòng được chỉ định
async fn publish_handler(
    State(state): State<Arc<AppState>>,
    Json(payload): Json<PublishPayload>,
) -> impl IntoResponse {
    let room = payload.room.unwrap_or_else(|| "general".to_string()); // [M] Xác định phòng đích cần phát tin
    let tx = state.get_or_create_room(&room).await; // [M] Lấy kênh phát sóng của phòng đích
    let event = HubEvent {
        room: room.clone(), // [M] Gắn tên phòng vào dữ liệu sự kiện
        sender: payload.sender,
        message: payload.message,
    };
    let serialized = serde_json::to_string(&event).unwrap_or_default();

    let receivers = tx.send(serialized).unwrap_or(0); // [M] Chỉ phát tin tới các client thuộc phòng đích
    println!("[PUBLISH -> ROOM '{room}'] Phat tin toi {receivers} client: {}", event.message); // [M]

    Json(PublishResponse {
        status: "ok",
        receivers,
    })
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let addr = env::args()
        .nth(1)
        .unwrap_or_else(|| "127.0.0.1:18082".to_string());

    let state = Arc::new(AppState::new()); // [M] Khởi tạo AppState quản lý đa phòng

    let app = Router::new()
        .route("/", get(index_page))
        .route("/sse", get(sse_handler))
        .route("/ws", get(ws_handler)) // [M] Đăng ký endpoint WebSocket 2 chiều
        .route("/publish", post(publish_handler))
        .with_state(state);

    let listener = tokio::net::TcpListener::bind(&addr).await?;
    println!("[PUBSUB HUB] Dang chay tai http://{addr}");
    println!("  - Trinh duyet (WS + SSE): http://{addr}/");
    println!("  - Nghe SSE theo phong   : curl.exe -N \"http://{addr}/sse?room=rust&user=cli\"");

    axum::serve(listener, app).await?;
    Ok(())
}

// 2. Chạy và kiểm tra Multi-Room (WebSocket + SSE)
// Terminal 1 (Chạy Hub):
// cargo run
// Trình duyệt (Mở 2 tab tại [http://127.0.0.1:18082/](http://127.0.0.1:18082/)):
// Tab 1: Để mặc định Room: general, bấm Gui WebSocket — cả khung WebSocket và SSE của Tab 1 đều nhận tin ngay lập tức.
// Tab 2: Đổi Room thành rust, bấm Ket noi Room rồi gửi tin — tin nhắn chỉ xuất hiện ở Tab 2, hoàn toàn không làm nhiễu Tab 1 (general).
// Terminal 2 (Kiểm chứng đồng bộ CLI SSE với phòng rust):
// curl.exe -N "http://127.0.0.1:18082/sse?room=rust&user=cli-watcher"

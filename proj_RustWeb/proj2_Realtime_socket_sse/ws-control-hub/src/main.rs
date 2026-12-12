// Sang Bước 4 (Bước cuối của ws-control-hub): Đẩy luồng sự kiện & log realtime qua SSE (GET /events).

// Cơ chế hoạt động:

// Khác với mpsc (1 người nhận duy nhất cho từng Worker), tokio::sync::broadcast cho phép 1 người phát — nhiều người nghe.

// Mỗi khi có Worker kết nối, gửi log/heartbeat, hoặc ngắt kết nối, Hub bắn tin vào kênh broadcast. Tất cả trình duyệt hoặc terminal đang mở kết nối tới GET /events sẽ nhận được dòng sự kiện ngay lập tức qua chuẩn Server-Sent Events (SSE).

use axum::{
    extract::{
        ws::{Message, WebSocket, WebSocketUpgrade},
        Path, State,
    },
    http::StatusCode,
    response::{
        sse::{Event, KeepAlive, Sse}, // [M] Các kiểu dữ liệu chuẩn của Axum để trả về luồng Server-Sent Events
        IntoResponse,
    },
    routing::{get, post},
    Json, Router,
};
use serde::Deserialize;
use serde_json::json;
use std::{
    collections::HashMap,
    convert::Infallible, // [M] Kiểu lỗi "không bao giờ xảy ra" dùng cho luồng SSE
    sync::{Arc, Mutex},
};
use tokio::{
    net::TcpListener,
    sync::{broadcast, mpsc}, // [M] Thêm broadcast để phát sóng sự kiện tới nhiều client cùng lúc
};
use tokio_stream::{wrappers::BroadcastStream, Stream, StreamExt as _}; // [M] Bọc Receiver của broadcast thành Stream

#[derive(Clone)] // [M] Bỏ Default tự động vì broadcast::Sender không có sẵn Default
struct HubState {
    workers: Arc<Mutex<HashMap<String, mpsc::Sender<String>>>>,
    events_tx: broadcast::Sender<String>, // [M] Kênh phát sóng sự kiện realtime tới mọi client đang nghe SSE
}
impl Default for HubState { // [M] Tự định nghĩa hàm khởi tạo mặc định cho HubState
    fn default() -> Self {
        let (events_tx, _) = broadcast::channel(100); // [M] Tạo kênh broadcast sức chứa tối đa 100 tin nhắn đệm
        Self {
            workers: Arc::new(Mutex::new(HashMap::new())), // [M] Khởi tạo bảng workers rỗng
            events_tx, // [M] Lưu đầu phát sóng vào state dùng chung
        }
    }
}

#[derive(Deserialize)]
struct CommandReq {
    command: String,
}

async fn list_workers(State(state): State<HubState>) -> Json<Vec<String>> {
    let map = state.workers.lock().unwrap();
    let ids: Vec<String> = map.keys().cloned().collect();
    Json(ids)
}

async fn send_command(
    Path(worker_id): Path<String>,
    State(state): State<HubState>,
    Json(payload): Json<CommandReq>,
) -> impl IntoResponse {
    let tx_opt = {
        let map = state.workers.lock().unwrap();
        map.get(&worker_id).cloned()
    };

    match tx_opt {
        Some(tx) => match tx.send(payload.command.clone()).await {
            Ok(_) => {
                let _ = state.events_tx.send(format!("[CMD -> {}] {}", worker_id, payload.command)); // [M] Phát sóng sự kiện vừa ra lệnh lên SSE
                (
                    StatusCode::OK,
                    Json(json!({ "status": "sent", "worker_id": worker_id, "command": payload.command })),
                )
                    .into_response()
            }
            Err(_) => (
                StatusCode::BAD_GATEWAY,
                Json(json!({ "error": "Worker da ngat ket noi dot ngot" })),
            )
                .into_response(),
        },
        None => (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": format!("Worker '{}' khong online", worker_id) })),
        )
            .into_response(),
    }
}

async fn sse_events( // [M] Handler GET /events mở kết nối HTTP stream đẩy sự kiện một chiều (SSE)
    State(state): State<HubState>, // [M] Lấy HubState để đăng ký nhận tin từ kênh broadcast
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> { // [M] Trả về luồng sự kiện SSE
    let rx = state.events_tx.subscribe(); // [M] Tạo một đầu nhận (Receiver) riêng cho client vừa kết nối
    let stream = BroadcastStream::new(rx).filter_map(|res| match res { // [M] Chuyển Receiver thành Stream và lọc bỏ lỗi trễ nhịp
        Ok(msg) => Some(Ok(Event::default().data(msg))), // [M] Đóng gói chuỗi tin nhắn thành chuẩn SSE Event
        Err(_) => None, // [M] Bỏ qua nếu client đọc quá chậm khiến tin cũ bị ghi đè
    });
    Sse::new(stream).keep_alive(KeepAlive::default()) // [M] Trả về SSE kèm tín hiệu ping giữ kết nối không bị ngắt
}

async fn ws_handler(
    Path(worker_id): Path<String>,
    State(state): State<HubState>,
    ws: WebSocketUpgrade,
) -> impl IntoResponse {
    ws.on_upgrade(move |socket| handle_socket(socket, worker_id, state))
}

async fn handle_socket(mut socket: WebSocket, worker_id: String, state: HubState) {
    let (tx, mut rx) = mpsc::channel::<String>(32);
    state.workers.lock().unwrap().insert(worker_id.clone(), tx);
    println!("[Hub] Worker '{}' da ket noi!", worker_id);
    let _ = state.events_tx.send(format!("[CONNECT] Worker '{}' online", worker_id)); // [M] Phát sóng thông báo worker vừa online

    loop {
        tokio::select! {
            msg = socket.recv() => {
                match msg {
                    Some(Ok(Message::Text(text))) => {
                        println!("[Hub <- {}] {}", worker_id, text);
                        let _ = state.events_tx.send(format!("[{}] {}", worker_id, text)); // [M] Đẩy log/heartbeat của worker ra luồng SSE
                    }
                    Some(Ok(Message::Close(_))) | None => {
                        break;
                    }
                    _ => {}
                }
            }
            Some(cmd) = rx.recv() => {
                if socket.send(Message::Text(cmd.into())).await.is_err() {
                    break;
                }
            }
        }
    }

    state.workers.lock().unwrap().remove(&worker_id);
    println!("[Hub] Worker '{}' da ngat ket noi.", worker_id);
    let _ = state.events_tx.send(format!("[DISCONNECT] Worker '{}' offline", worker_id)); // [M] Phát sóng thông báo worker vừa offline
}

#[tokio::main]
async fn main() {
    let state = HubState::default();

    let app = Router::new()
        .route("/ws/{worker_id}", get(ws_handler))
        .route("/workers", get(list_workers))
        .route("/workers/{worker_id}/command", post(send_command))
        .route("/events", get(sse_events)) // [M] Đăng ký endpoint SSE cho dashboard theo dõi log realtime
        .with_state(state);

    let listener = TcpListener::bind("127.0.0.1:3000").await.unwrap();
    println!("WS Control Hub dang chay tai http://127.0.0.1:3000");
    axum::serve(listener, app).await.unwrap();
}

// 3. Chạy và kiểm tra luồng sự kiện Realtime
// Terminal 1 (chạy Hub):

// PowerShell


// cargo run
// Terminal 2 (đóng vai trò màn hình giám sát, hứng luồng SSE trực tiếp — cờ -N tắt bộ đệm để chữ hiện ra ngay lập tức):

// PowerShell


// curl.exe -N http://127.0.0.1:3000/events
// Terminal 3 (giả lập Worker kết nối, gửi log và ngắt kết nối):

// PowerShell


// $ws = New-Object System.Net.WebSockets.ClientWebSocket
// $ct = [System.Threading.CancellationToken]::None
// $ws.ConnectAsync([Uri]"ws://127.0.0.1:3000/ws/worker-windows-01", $ct).Wait()

// $bytes = [System.Text.Encoding]::UTF8.GetBytes("Task completed: backup_db OK")
// $seg = New-Object System.ArraySegment[byte] -ArgumentList @(,$bytes)
// $ws.SendAsync($seg, [System.Net.WebSockets.WebSocketMessageType]::Text, $true, $ct).Wait()

// Start-Sleep -Seconds 1
// $ws.CloseOutputAsync([System.Net.WebSockets.WebSocketCloseStatus]::NormalClosure, "bye", $ct).Wait()
// Nhìn sang Terminal 2, bạn sẽ thấy 3 dòng data: [CONNECT]..., data: [worker-windows-01] Task completed..., và data: [DISCONNECT]... tự động nhảy lên theo đúng thời gian thực.
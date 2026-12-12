// Sang Bước 3: Gửi lệnh điều khiển từ HTTP API xuống đúng Worker (POST /workers/{worker_id}/command).

// Luồng dữ liệu ở bước này:
// Admin (HTTP POST) ➔ send_command tìm tx của worker_id trong HubState ➔ đẩy lệnh vào kênh mpsc ➔ tokio::select! trong handle_socket bắt được ở nhánh 2 và bắn qua WebSocket xuống đúng máy Worker.

use axum::{
    extract::{
        ws::{Message, WebSocket, WebSocketUpgrade},
        Path, State,
    },
    http::StatusCode, // [M] Mã trạng thái HTTP (200 OK, 404 Not Found, 502 Bad Gateway)
    response::IntoResponse,
    routing::{get, post}, // [M] Thêm post để nhận lệnh điều khiển qua HTTP POST
    Json,
    Router,
};
use serde::Deserialize; // [M] Trait chuyển chuỗi JSON gửi lên thành struct CommandReq
use serde_json::json; // [M] Macro tạo nhanh JSON trả về cho client
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};
use tokio::{net::TcpListener, sync::mpsc};

#[derive(Clone, Default)]
struct HubState {
    workers: Arc<Mutex<HashMap<String, mpsc::Sender<String>>>>,
}

#[derive(Deserialize)] // [M] Cho phép Axum tự đọc JSON body {"command": "..."}
struct CommandReq { // [M] Dữ liệu đầu vào khi gọi API ra lệnh cho worker
    command: String, // [M] Nội dung lệnh cần đẩy xuống worker (vd: "restart_service")
}

async fn list_workers(State(state): State<HubState>) -> Json<Vec<String>> {
    let map = state.workers.lock().unwrap();
    let ids: Vec<String> = map.keys().cloned().collect();
    Json(ids)
}

async fn send_command( // [M] Handler POST /workers/{worker_id}/command đẩy lệnh xuống worker
    Path(worker_id): Path<String>, // [M] Lấy tên worker đích từ URL
    State(state): State<HubState>, // [M] Lấy HubState để tìm kênh gửi của worker
    Json(payload): Json<CommandReq>, // [M] Đọc nội dung lệnh từ body JSON
) -> impl IntoResponse { // [M] Trả về HTTP Status + JSON thông báo
    let tx_opt = { // [M] Mở block riêng để khóa Mutex ngắn nhất có thể và nhả khóa ngay trước .await
        let map = state.workers.lock().unwrap(); // [M] Khóa Mutex tra cứu bảng workers
        map.get(&worker_id).cloned() // [M] Clone đầu gửi Sender (rất nhẹ) rồi tự động nhả khóa khi hết block
    }; // [M] MutexGuard được giải phóng tại đây, tránh lỗi giữ khóa qua điểm .await

    match tx_opt { // [M] Kiểm tra worker có đang online không
        Some(tx) => match tx.send(payload.command.clone()).await { // [M] Đẩy lệnh vào kênh riêng của worker
            Ok(_) => ( // [M] Đẩy vào kênh thành công
                StatusCode::OK, // [M] Trả mã 200 OK
                Json(json!({ "status": "sent", "worker_id": worker_id, "command": payload.command })), // [M] Xác nhận đã gửi
            )
                .into_response(),
            Err(_) => ( // [M] Kênh đã đóng do worker vừa rớt mạng đúng lúc gửi
                StatusCode::BAD_GATEWAY, // [M] Trả mã 502 Bad Gateway
                Json(json!({ "error": "Worker da ngat ket noi dot ngot" })), // [M] Báo lỗi mất kết nối
            )
                .into_response(),
        },
        None => ( // [M] Không tìm thấy worker_id trong danh sách online
            StatusCode::NOT_FOUND, // [M] Trả mã 404 Not Found
            Json(json!({ "error": format!("Worker '{}' khong online", worker_id) })), // [M] Báo lỗi rõ ràng
        )
            .into_response(),
    }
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

    loop {
        tokio::select! {
            msg = socket.recv() => {
                match msg {
                    Some(Ok(Message::Text(text))) => {
                        println!("[Hub <- {}] {}", worker_id, text);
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
}

#[tokio::main]
async fn main() {
    let state = HubState::default();

    let app = Router::new()
        .route("/ws/{worker_id}", get(ws_handler))
        .route("/workers", get(list_workers))
        .route("/workers/{worker_id}/command", post(send_command)) // [M] Đăng ký API gửi lệnh xuống worker
        .with_state(state);

    let listener = TcpListener::bind("127.0.0.1:3000").await.unwrap();
    println!("WS Control Hub dang chay tai ws://127.0.0.1:3000/ws/{{worker_id}}");
    axum::serve(listener, app).await.unwrap();
}

// 3. Chạy và kiểm tra luồng điều khiển 2 chiều
// Terminal 1 (chạy Hub):

// PowerShell


// cargo run
// Terminal 2 (giả lập worker-linux-01 kết nối và đứng chờ nhận lệnh từ Hub):

// PowerShell


// $ws = New-Object System.Net.WebSockets.ClientWebSocket
// $ct = [System.Threading.CancellationToken]::None
// $ws.ConnectAsync([Uri]"ws://127.0.0.1:3000/ws/worker-linux-01", $ct).Wait()

// # Đứng chờ nhận lệnh từ Hub bắn xuống (lệnh này sẽ block cho tới khi Terminal 3 gửi lệnh)
// $buf = New-Object byte[] 1024
// $recvSeg = New-Object System.ArraySegment[byte] -ArgumentList @(,$buf)
// $res = $ws.ReceiveAsync($recvSeg, $ct).Result
// Write-Host "Worker nhan duoc lenh:" ([System.Text.Encoding]::UTF8.GetString($buf, 0, $res.Count))
// Terminal 3 (bắn lệnh từ HTTP API xuống worker-linux-01):

// PowerShell


// Invoke-RestMethod -Uri "http://127.0.0.1:3000/workers/worker-linux-01/command" -Method Post -ContentType "application/json" -Body '{"command": "systemctl restart nginx"}'
// Ngay khi Terminal 3 chạy xong, nhìn sang Terminal 2 sẽ thấy dòng Worker nhan duoc lenh: systemctl restart nginx bật ra tức thì.
// Dòng chữ Hub da nhan: Worker-01 xin chao! hiện ra là Bước 1 đã chạy thông suốt rồi. Lỗi ở dòng cuối (CloseAsync) chỉ do ClientWebSocket của .NET trong PowerShell chờ đọc gói tin đóng từ server; dùng CloseOutputAsync sẽ đóng êm không báo lỗi.

// Sang Bước 2: Định danh Worker (/ws/{worker_id}) & Lưu kênh gửi lệnh riêng trong HubState.

use axum::{
    extract::{
        ws::{Message, WebSocket, WebSocketUpgrade},
        Path,
        State, // [M] Thêm Path để lấy {worker_id} trên URL và State để dùng HubState
    },
    response::IntoResponse,
    routing::get,
    Json,
    Router, // [M] Thêm Json để trả danh sách worker đang online
};

use std::{
    collections::HashMap, // [M] Lưu bảng ánh xạ worker_id -> kênh gửi lệnh
    sync::{Arc, Mutex},   // [M] Chia sẻ danh sách worker an toàn giữa các kết nối đồng thời
};
use tokio::{
    net::TcpListener,
    sync::mpsc, // [M] Kênh truyền tin nội bộ bất đồng bộ gửi lệnh tới từng worker
};

#[derive(Clone, Default)] // [M] Clone để truyền vào Router; Default để khởi tạo nhanh HashMap rỗng
struct HubState {
    // [M] Trạng thái dùng chung của toàn bộ Control Hub
    workers: Arc<Mutex<HashMap<String, mpsc::Sender<String>>>>, // [M] Bảng lưu đầu gửi (Sender) của từng worker online
}

async fn list_workers(State(state): State<HubState>) -> Json<Vec<String>> { // [M] API GET /workers xem danh sách worker đang kết nối
    let map = state.workers.lock().unwrap(); // [M] Khóa Mutex để đọc danh sách key
    let ids: Vec<String> = map.keys().cloned().collect(); // [M] Gom toàn bộ worker_id đang online thành Vec
    Json(ids) // [M] Trả về mảng JSON các worker_id
}

async fn ws_handler(
    Path(worker_id): Path<String>, // [M] Trích xuất tên định danh worker từ URL /ws/{worker_id}
    State(state): State<HubState>, // [M] Lấy HubState dùng chung
    ws: WebSocketUpgrade,
) -> impl IntoResponse {
    ws.on_upgrade(move |socket| handle_socket(socket, worker_id, state)) // [M] Chuyển socket kèm worker_id và state vào xử lý
}

async fn handle_socket(mut socket: WebSocket, worker_id: String, state: HubState) { // [M] Nhận thêm worker_id và state
    let (tx, mut rx) = mpsc::channel::<String>(32); // [M] Tạo kênh riêng sức chứa 32 lệnh cho worker này
    state.workers.lock().unwrap().insert(worker_id.clone(), tx); // [M] Đăng ký đầu gửi (tx) của worker vào HubState
    println!("[Hub] Worker '{}' da ket noi!", worker_id); // [M] Ghi log worker vừa online

    loop { // [M] Vòng lặp lắng nghe đồng thời 2 chiều: từ Worker lên và từ Hub xuống
        tokio::select! { // [M] Chờ sự kiện nào đến trước thì xử lý ngay sự kiện đó
            msg = socket.recv() => { // [M] Nhánh 1: Nhận dữ liệu từ Worker gửi lên qua WebSocket
                match msg { // [M] Kiểm tra gói tin từ Worker
                    Some(Ok(Message::Text(text))) => { // [M] Worker gửi chuỗi văn bản (log, heartbeat, kết quả...)
                        println!("[Hub <- {}] {}", worker_id, text); // [M] In nội dung kèm tên worker gửi lên
                    }
                    Some(Ok(Message::Close(_))) | None => { // [M] Worker chủ động đóng hoặc rớt mạng
                        break; // [M] Thoát vòng lặp để dọn dẹp kết nối
                    }
                    _ => {} // [M] Bỏ qua các frame Ping/Pong/Binary
                }
            }
            Some(cmd) = rx.recv() => { // [M] Nhánh 2: Có lệnh mới đẩy vào kênh rx dành cho worker này
                if socket.send(Message::Text(cmd.into())).await.is_err() { // [M] Đẩy lệnh xuống Worker qua WebSocket
                    break; // [M] Nếu gửi lỗi (mất kết nối) thì thoát vòng lặp
                }
            }
        }
    }

    state.workers.lock().unwrap().remove(&worker_id); // [M] Xóa worker khỏi danh sách online khi ngắt kết nối
    println!("[Hub] Worker '{}' da ngat ket noi.", worker_id); // [M] Ghi log worker offline
}

#[tokio::main]
async fn main() {
    let state = HubState::default(); // [M] Khởi tạo HubState rỗng ban đầu

    let app = Router::new()
        .route("/ws/{worker_id}", get(ws_handler)) // [M] Đổi route thành /ws/{worker_id} để định danh từng worker
        .route("/workers", get(list_workers)) // [M] Thêm route xem danh sách worker đang online
        .with_state(state); // [M] Gắn state dùng chung cho toàn bộ Router

    let listener = TcpListener::bind("127.0.0.1:3000").await.unwrap();
    println!("WS Control Hub dang chay tai ws://127.0.0.1:3000/ws/{{worker_id}}"); // [M] Cập nhật log đường dẫn
    axum::serve(listener, app).await.unwrap();
}

// 2. Chạy và kiểm tra
// Terminal 1 (chạy Hub):

// PowerShell


// cargo run
// Terminal 2 (giả lập worker-linux-01 kết nối và giữ sống kết nối):

// PowerShell


// $ws = New-Object System.Net.WebSockets.ClientWebSocket
// $ct = [System.Threading.CancellationToken]::None
// $ws.ConnectAsync([Uri]"ws://127.0.0.1:3000/ws/worker-linux-01", $ct).Wait()

// $bytes = [System.Text.Encoding]::UTF8.GetBytes("Heartbeat: CPU 12%, RAM 34%")
// $seg = New-Object System.ArraySegment[byte] -ArgumentList @(,$bytes)
// $ws.SendAsync($seg, [System.Net.WebSockets.WebSocketMessageType]::Text, $true, $ct).Wait()
// (Giữ nguyên Terminal 2 chưa đóng kết nối để xem worker đang online.)

// Terminal 3 (gọi API kiểm tra danh sách worker đang online):

// PowerShell


// Invoke-RestMethod -Uri "http://127.0.0.1:3000/workers" -Method Get
// Sau đó quay lại Terminal 2 chạy $ws.CloseOutputAsync([System.Net.WebSockets.WebSocketCloseStatus]::NormalClosure, "bye", $ct).Wait() sẽ thấy Terminal 1 báo Worker 'worker-linux-01' da ngat ket noi. và gọi lại /workers sẽ trả về rỗng. Xong báo mình để sang Bước 3: Gửi lệnh điều khiển từ HTTP API xuống đúng Worker (POST /workers/{id}/command) nhé!

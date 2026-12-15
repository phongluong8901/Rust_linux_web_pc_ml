// --- 1. IMPORT CÁC THƯ VIỆN CẦN THIẾT ---
use axum::{
    extract::{
        ws::{Message as AxumMsg, WebSocket, WebSocketUpgrade}, // WebSocket phía Master (Axum)
        State,
    },
    response::{Html, IntoResponse},
    routing::get,
    Json, Router,
};
use futures_util::{SinkExt, StreamExt}; // Thao tác đọc/ghi trên luồng WebSocket của Worker
use serde::{Deserialize, Serialize}; // Serialize/Deserialize gói tin JSON
use std::collections::HashMap; // Bảng lưu danh sách các Worker đang kết nối trên Master
use std::env; // Đọc tham số dòng lệnh (`master` hoặc `worker`)
use std::sync::{Arc, Mutex}; // Chia sẻ danh sách Worker an toàn giữa các kết nối
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use sysinfo::System; // Đọc % CPU và RAM trên Worker
use tokio_tungstenite::{
    connect_async,
    tungstenite::Message as ClientMsg, // WebSocket phía Worker (tungstenite)
};

// --- 2. GIAO THỨC GÓI TIN GIỮA WORKER VÀ MASTER ---

// Các loại gói tin Worker gửi lên Master
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "type")]
enum WorkerMessage {
    // Gửi định kỳ mỗi 2 giây để báo còn sống và cập nhật tài nguyên
    Heartbeat {
        worker_id: String,
        os: String,
        cpu_percent: f32,
        ram_used_gb: f64,
        ram_total_gb: f64,
    },
}

// Trạng thái của 1 Worker được Master lưu trong bộ nhớ và trả về cho Dashboard
#[derive(Debug, Clone, Serialize)]
struct WorkerInfo {
    worker_id: String,
    os: String,
    cpu_percent: f32,
    ram_used_gb: f64,
    ram_total_gb: f64,
    last_seen_secs: u64,
}

// Trạng thái dùng chung của Master Server
#[derive(Clone)]
struct MasterState {
    workers: Arc<Mutex<HashMap<String, WorkerInfo>>>,
}

// Lấy mốc thời gian Unix (giây) hiện tại
fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

// --- 3. GIAO DIỆN WEB DASHBOARD CỦA MASTER ---

const MASTER_HTML: &str = r#"<!DOCTYPE html>
<html lang="vi">
<head>
  <meta charset="UTF-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1.0" />
  <title>Remote Fleet Master (RustPC)</title>
  <style>
    body { margin: 0; font-family: system-ui, sans-serif; background: #10131a; color: #e6e9ef; padding: 20px; }
    h1 { margin-top: 0; font-size: 22px; }
    .sub { color: #94a3b8; margin-bottom: 16px; font-size: 14px; }
    table { width: 100%; border-collapse: collapse; background: #181d27; border-radius: 8px; overflow: hidden; }
    th, td { padding: 12px 14px; text-align: left; border-bottom: 1px solid #262e3f; }
    th { background: #1f2634; color: #93c5fd; font-size: 13px; text-transform: uppercase; }
    .dot { display: inline-block; width: 10px; height: 10px; border-radius: 50%; background: #4ade80; margin-right: 6px; }
    .empty { text-align: center; color: #94a3b8; padding: 28px; }
  </style>
</head>
<body>
  <h1>Remote Fleet — Master Dashboard</h1>
  <div class="sub">Giam sat cac Worker ket noi nguoc qua Reverse WebSocket (tu cap nhat moi 1.5s)</div>
  <table>
    <thead>
      <tr>
        <th>Worker ID</th>
        <th>He dieu hanh</th>
        <th>CPU</th>
        <th>RAM</th>
        <th>Trang thai</th>
      </tr>
    </thead>
    <tbody id="workerRows">
      <tr><td colspan="5" class="empty">Chua co Worker nao ket noi...</td></tr>
    </tbody>
  </table>

  <script>
    async function refreshWorkers() {
      try {
        const res = await fetch('/api/workers');
        const list = await res.json();
        const tbody = document.getElementById('workerRows');

        if (!list.length) {
          tbody.innerHTML = '<tr><td colspan="5" class="empty">Chua co Worker nao ket noi...</td></tr>';
          return;
        }

        tbody.innerHTML = list.map(w => `
          <tr>
            <td><strong>${w.worker_id}</strong></td>
            <td>${w.os}</td>
            <td>${w.cpu_percent.toFixed(1)}%</td>
            <td>${w.ram_used_gb.toFixed(2)} / ${w.ram_total_gb.toFixed(2)} GB</td>
            <td><span class="dot"></span>Online</td>
          </tr>
        `).join('');
      } catch (e) {
        console.error(e);
      }
    }
    refreshWorkers();
    setInterval(refreshWorkers, 1500);
  </script>
</body>
</html>
"#;

// --- 4. PHÍA MASTER SERVER (AXUM) ---

async fn index_handler() -> Html<&'static str> {
    Html(MASTER_HTML)
}

// GET /api/workers -> Trả về danh sách các Worker đang kết nối dạng JSON
async fn list_workers_handler(State(state): State<MasterState>) -> Json<Vec<WorkerInfo>> {
    let guard = state.workers.lock().unwrap();
    let mut list: Vec<WorkerInfo> = guard.values().cloned().collect();
    list.sort_by(|a, b| a.worker_id.cmp(&b.worker_id));
    Json(list)
}

// GET /ws/worker -> Chấp nhận kết nối Reverse WebSocket từ Worker
async fn worker_ws_handler(
    State(state): State<MasterState>,
    ws: WebSocketUpgrade,
) -> impl IntoResponse {
    ws.on_upgrade(move |socket| handle_worker_socket(socket, state))
}

// Vòng lặp đọc Heartbeat từ 1 Worker; tự xóa khỏi danh sách khi Worker ngắt kết nối
async fn handle_worker_socket(mut socket: WebSocket, state: MasterState) {
    let mut current_worker_id: Option<String> = None;

    while let Some(Ok(msg)) = socket.recv().await {
        if let AxumMsg::Text(txt) = msg {
            match serde_json::from_str::<WorkerMessage>(&txt) {
                Ok(WorkerMessage::Heartbeat {
                    worker_id,
                    os,
                    cpu_percent,
                    ram_used_gb,
                    ram_total_gb,
                }) => {
                    if current_worker_id.is_none() {
                        println!("[MASTER] Worker '{}' ({os}) da ket noi!", worker_id);
                        current_worker_id = Some(worker_id.clone());
                    }

                    let info = WorkerInfo {
                        worker_id: worker_id.clone(),
                        os,
                        cpu_percent,
                        ram_used_gb,
                        ram_total_gb,
                        last_seen_secs: now_secs(),
                    };
                    state.workers.lock().unwrap().insert(worker_id, info);
                }
                Err(e) => eprintln!("[MASTER] Goi tin loi tu worker: {e}"),
            }
        }
    }

    // Khi vòng lặp kết thúc -> Worker đã đóng kết nối -> gỡ khỏi bảng Online
    if let Some(id) = current_worker_id {
        state.workers.lock().unwrap().remove(&id);
        println!("[MASTER] Worker '{id}' da ngat ket noi.");
    }
}

async fn run_master(port: u16) {
    let state = MasterState {
        workers: Arc::new(Mutex::new(HashMap::new())),
    };

    let app = Router::new()
        .route("/", get(index_handler))
        .route("/api/workers", get(list_workers_handler))
        .route("/ws/worker", get(worker_ws_handler))
        .with_state(state);

    let bind_addr = format!("0.0.0.0:{port}");
    let listener = tokio::net::TcpListener::bind(&bind_addr)
        .await
        .expect("Khong mo duoc cong Master");

    println!("[MASTER] Dashboard dang chay tai: http://127.0.0.1:{port}");
    println!("[MASTER] Worker ket noi vao:      ws://127.0.0.1:{port}/ws/worker");
    axum::serve(listener, app).await.unwrap();
}

// --- 5. PHÍA WORKER AGENT (REVERSE WEBSOCKET CLIENT) ---

async fn run_worker(master_url: String, worker_id: String) {
    println!("[WORKER '{worker_id}'] Dang ket noi nguoc toi {master_url}...");

    let (ws_stream, _) = match connect_async(&master_url).await {
        Ok(pair) => pair,
        Err(e) => {
            eprintln!("[WORKER] Khong ket noi duoc toi Master: {e}");
            return;
        }
    };

    println!("[WORKER '{worker_id}'] Da ket noi thanh cong! Bat dau gui Heartbeat moi 2s...");
    let (mut write, _read) = ws_stream.split();

    let mut sys = System::new_all();
    let os_name = format!("{} ({})", env::consts::OS, env::consts::ARCH);

    loop {
        sys.refresh_cpu_usage();
        sys.refresh_memory();

        let msg = WorkerMessage::Heartbeat {
            worker_id: worker_id.clone(),
            os: os_name.clone(),
            cpu_percent: sys.global_cpu_usage(),
            ram_used_gb: sys.used_memory() as f64 / 1_073_741_824.0,
            ram_total_gb: sys.total_memory() as f64 / 1_073_741_824.0,
        };

        let json = serde_json::to_string(&msg).unwrap();
        if let Err(e) = write.send(ClientMsg::Text(json)).await {
            eprintln!("[WORKER] Mat ket noi voi Master: {e}");
            break;
        }

        tokio::time::sleep(Duration::from_secs(2)).await;
    }
}

// --- 6. HÀM MAIN ĐIỀU PHỐI CHẾ ĐỘ MASTER HOẶC WORKER ---

#[tokio::main]
async fn main() {
    let args: Vec<String> = env::args().collect();

    match args.get(1).map(String::as_str) {
        Some("master") => {
            let port = args
                .get(2)
                .and_then(|s| s.parse::<u16>().ok())
                .unwrap_or(8095);
            run_master(port).await;
        }
        Some("worker") => {
            let url = args
                .get(2)
                .cloned()
                .unwrap_or_else(|| "ws://127.0.0.1:8095/ws/worker".into());
            let name = args.get(3).cloned().unwrap_or_else(|| {
                env::var("COMPUTERNAME")
                    .or_else(|_| env::var("HOSTNAME"))
                    .unwrap_or_else(|_| "worker-1".into())
            });
            run_worker(url, name).await;
        }
        _ => {
            eprintln!("Cach dung:");
            eprintln!("  Chay Master: cargo run -- master [port]");
            eprintln!("  Chay Worker: cargo run -- worker [ws://IP:PORT/ws/worker] [ten_worker]");
        }
    }
}

// 4. Chạy và kiểm tra
// Mở 2–3 cửa sổ PowerShell để giả lập nhiều máy cùng kết nối về 1 Master:

// Cửa sổ 1 (Master):

// PowerShell


// cargo run -- master 8095
// Cửa sổ 2 (Worker 1):

// PowerShell


// cargo run -- worker ws://127.0.0.1:8095/ws/worker win-pc-01
// Cửa sổ 3 (Worker 2):

// PowerShell


// cargo run -- worker ws://127.0.0.1:8095/ws/worker orange-pi-02
// Mở trình duyệt vào [http://127.0.0.1:8095](http://127.0.0.1:8095) — bạn sẽ thấy cả 2 Worker hiện Online kèm CPU/RAM cập nhật liên tục; thử bấm Ctrl+C tắt 1 Worker, dòng đó sẽ tự biến mất khỏi Dashboard ngay lập tức.

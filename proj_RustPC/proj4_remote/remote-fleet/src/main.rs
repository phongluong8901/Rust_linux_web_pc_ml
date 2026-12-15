// Sang Bước 3 (bước cuối của remote-fleet): thêm cơ chế tự động kết nối lại (Auto-Reconnect) cho Worker khi rớt mạng hoặc Master khởi động lại, và bảo mật bằng API Key (FLEET_KEY) cho cả kết nối Worker lẫn các API trên Dashboard.

use axum::{
    extract::{
        ws::{Message as AxumMsg, WebSocket, WebSocketUpgrade},
        Query, State, // [M] Đọc tham số ?key=... để xác thực API Key
    },
    http::StatusCode,
    response::{Html, IntoResponse},
    routing::{get, post},
    Json, Router,
};
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::env;
use std::process::Command;
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc, Mutex,
};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use sysinfo::System;
use tokio::sync::mpsc;
use tokio_tungstenite::{connect_async, tungstenite::Message as ClientMsg};

// --- GIAO THỨC 2 CHIỀU GIỮA MASTER VÀ WORKER ---

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "type")]
enum MasterCommand {
    ExecTask { task_id: String, cmd: String },
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "type")]
enum WorkerMessage {
    Heartbeat {
        worker_id: String,
        os: String,
        cpu_percent: f32,
        ram_used_gb: f64,
        ram_total_gb: f64,
    },
    TaskOutput {
        task_id: String,
        worker_id: String,
        cmd: String,
        exit_code: i32,
        stdout: String,
        stderr: String,
    },
}

#[derive(Debug, Clone, Serialize)]
struct WorkerInfo {
    worker_id: String,
    os: String,
    cpu_percent: f32,
    ram_used_gb: f64,
    ram_total_gb: f64,
    last_seen_secs: u64,
}

#[derive(Debug, Clone, Serialize)]
struct TaskResult {
    task_id: String,
    worker_id: String,
    cmd: String,
    exit_code: i32,
    stdout: String,
    stderr: String,
    timestamp: u64,
}

#[derive(Deserialize)]
struct ExecApiRequest {
    target: String,
    cmd: String,
}

// [M] Tham số xác thực truyền qua URL (?key=...)
#[derive(Deserialize)]
struct AuthQuery {
    key: Option<String>,
}

#[derive(Clone)]
struct MasterState {
    workers: Arc<Mutex<HashMap<String, WorkerInfo>>>,
    senders: Arc<Mutex<HashMap<String, mpsc::UnboundedSender<String>>>>,
    outputs: Arc<Mutex<Vec<TaskResult>>>,
    next_task_id: Arc<AtomicU64>,
    api_key: String, // [M] API Key bảo vệ Master & Worker
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

// [M] Kiểm tra API Key dùng chung cho mọi route
fn is_valid_key(state: &MasterState, auth: &AuthQuery) -> bool {
    auth.key.as_deref() == Some(state.api_key.as_str())
}

// --- GIAO DIỆN WEB DASHBOARD CỦA MASTER ---

const MASTER_HTML: &str = r#"<!DOCTYPE html>
<html lang="vi">
<head>
  <meta charset="UTF-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1.0" />
  <title>Remote Fleet Master (RustPC)</title>
  <style>
    body { margin: 0; font-family: system-ui, sans-serif; background: #10131a; color: #e6e9ef; padding: 20px; }
    .top { display: flex; flex-wrap: wrap; justify-content: space-between; align-items: center; gap: 12px; margin-bottom: 12px; }
    h1 { margin: 0; font-size: 22px; }
    h2 { font-size: 16px; margin: 20px 0 10px; color: #93c5fd; }
    .sub { color: #94a3b8; margin-bottom: 16px; font-size: 14px; }
    .auth-bar { display: flex; gap: 8px; align-items: center; }
    table { width: 100%; border-collapse: collapse; background: #181d27; border-radius: 8px; overflow: hidden; }
    th, td { padding: 12px 14px; text-align: left; border-bottom: 1px solid #262e3f; }
    th { background: #1f2634; color: #93c5fd; font-size: 13px; text-transform: uppercase; }
    .dot { display: inline-block; width: 10px; height: 10px; border-radius: 50%; background: #4ade80; margin-right: 6px; }
    .empty { text-align: center; color: #94a3b8; padding: 24px; }
    .exec-bar { display: flex; gap: 8px; flex-wrap: wrap; background: #181d27; padding: 12px; border-radius: 8px; border: 1px solid #262e3f; }
    select, input { padding: 8px 10px; border-radius: 6px; border: 1px solid #334155; background: #0f131a; color: #fff; }
    .grow { flex: 1; min-width: 220px; }
    button { background: #00a8e8; color: #09131a; border: none; padding: 8px 16px; border-radius: 6px; font-weight: 700; cursor: pointer; }
    .out-list { display: flex; flex-direction: column; gap: 10px; margin-top: 12px; }
    .out-card { background: #141923; border: 1px solid #262e3f; border-radius: 8px; padding: 10px 12px; }
    .out-head { font-size: 13px; color: #93c5fd; margin-bottom: 6px; display: flex; justify-content: space-between; }
    .out-card pre { margin: 0; font-family: Consolas, monospace; font-size: 13px; white-space: pre-wrap; color: #a7f3d0; }
  </style>
</head>
<body>
  <div class="top">
    <h1>Remote Fleet — Master Dashboard</h1>
    <!-- [M] Ô nhập API Key bảo mật -->
    <div class="auth-bar">
      <input id="keyInput" type="password" placeholder="API Key..." style="width: 150px;" onkeydown="if(event.key==='Enter') applyKey()" />
      <button onclick="applyKey()">Ket noi</button>
      <span id="authStatus" style="font-size: 13px; color: #fbbf24;">Chua nhap Key</span>
    </div>
  </div>
  <div class="sub">Giam sat & dieu khien nhieu Worker qua Reverse WebSocket (co Auto-Reconnect & API Key)</div>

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
      <tr><td colspan="5" class="empty">Nhap API Key de xem danh sach Worker...</td></tr>
    </tbody>
  </table>

  <h2>Gui lenh tu xa (Remote Exec)</h2>
  <div class="exec-bar">
    <select id="targetSelect">
      <option value="ALL">ALL (Tat ca Worker)</option>
    </select>
    <input id="cmdInput" class="grow" type="text" placeholder="Nhap lenh (vd: whoami, hostname, ipconfig)..." onkeydown="if(event.key==='Enter') sendExec()" />
    <button onclick="sendExec()">Chay Lenh</button>
  </div>

  <h2>Ket qua tra ve</h2>
  <div id="outputList" class="out-list">
    <div class="empty">Chua co lenh nao duoc chay...</div>
  </div>

  <script>
    let apiKey = localStorage.getItem('fleet_key') || '';
    const keyInput = document.getElementById('keyInput');
    const authStatus = document.getElementById('authStatus');
    keyInput.value = apiKey;

    function applyKey() {
      apiKey = keyInput.value.trim();
      localStorage.setItem('fleet_key', apiKey);
      refreshWorkers();
      refreshOutputs();
    }

    async function refreshWorkers() {
      if (!apiKey) return;
      try {
        const res = await fetch(`/api/workers?key=${encodeURIComponent(apiKey)}`);
        if (res.status === 401) {
          authStatus.textContent = 'Sai API Key';
          authStatus.style.color = '#f87171';
          return;
        }
        authStatus.textContent = 'Da xac thuc';
        authStatus.style.color = '#4ade80';

        const list = await res.json();
        const tbody = document.getElementById('workerRows');
        const select = document.getElementById('targetSelect');
        const prevVal = select.value;

        select.innerHTML = '<option value="ALL">ALL (Tat ca Worker)</option>' +
          list.map(w => `<option value="${w.worker_id}">${w.worker_id} (${w.os})</option>`).join('');
        if ([...select.options].some(o => o.value === prevVal)) select.value = prevVal;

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
      } catch (e) { console.error(e); }
    }

    async function sendExec() {
      const target = document.getElementById('targetSelect').value;
      const input = document.getElementById('cmdInput');
      const cmd = input.value.trim();
      if (!cmd || !apiKey) return;

      await fetch(`/api/exec?key=${encodeURIComponent(apiKey)}`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ target, cmd }),
      });
      input.value = '';
      setTimeout(refreshOutputs, 400);
    }

    async function refreshOutputs() {
      if (!apiKey) return;
      try {
        const res = await fetch(`/api/outputs?key=${encodeURIComponent(apiKey)}`);
        if (!res.ok) return;
        const list = await res.json();
        const box = document.getElementById('outputList');
        if (!list.length) return;

        box.innerHTML = list.slice().reverse().map(r => {
          const body = [r.stdout, r.stderr].filter(Boolean).join('\n') || '(Khong co output)';
          return `
            <div class="out-card">
              <div class="out-head">
                <span><strong>[${r.worker_id}]</strong> &gt; ${r.cmd}</span>
                <span>#${r.task_id} | exit=${r.exit_code}</span>
              </div>
              <pre>${body.replace(/</g, '&lt;')}</pre>
            </div>
          `;
        }).join('');
      } catch (e) { console.error(e); }
    }

    if (apiKey) applyKey();
    setInterval(refreshWorkers, 1500);
    setInterval(refreshOutputs, 1500);
  </script>
</body>
</html>
"#;

// --- PHÍA MASTER SERVER ---

async fn index_handler() -> Html<&'static str> {
    Html(MASTER_HTML)
}

// [M] Kiểm tra API Key trước khi trả danh sách Worker
async fn list_workers_handler(
    State(state): State<MasterState>,
    Query(auth): Query<AuthQuery>,
) -> impl IntoResponse {
    if !is_valid_key(&state, &auth) {
        return (StatusCode::UNAUTHORIZED, "Sai API Key").into_response();
    }
    let guard = state.workers.lock().unwrap();
    let mut list: Vec<WorkerInfo> = guard.values().cloned().collect();
    list.sort_by(|a, b| a.worker_id.cmp(&b.worker_id));
    Json(list).into_response()
}

// [M] Kiểm tra API Key trước khi trả lịch sử kết quả lệnh
async fn list_outputs_handler(
    State(state): State<MasterState>,
    Query(auth): Query<AuthQuery>,
) -> impl IntoResponse {
    if !is_valid_key(&state, &auth) {
        return (StatusCode::UNAUTHORIZED, "Sai API Key").into_response();
    }
    let guard = state.outputs.lock().unwrap();
    Json(guard.clone()).into_response()
}

// [M] Kiểm tra API Key trước khi phát lệnh xuống Worker
async fn exec_task_handler(
    State(state): State<MasterState>,
    Query(auth): Query<AuthQuery>,
    Json(req): Json<ExecApiRequest>,
) -> impl IntoResponse {
    if !is_valid_key(&state, &auth) {
        return (StatusCode::UNAUTHORIZED, "Sai API Key").into_response();
    }

    let cmd = req.cmd.trim().to_string();
    if cmd.is_empty() {
        return (StatusCode::BAD_REQUEST, "Lenh khong duoc rong").into_response();
    }

    let id = state.next_task_id.fetch_add(1, Ordering::Relaxed);
    let task_id = format!("T{id}");
    let payload = serde_json::to_string(&MasterCommand::ExecTask {
        task_id: task_id.clone(),
        cmd: cmd.clone(),
    })
    .unwrap();

    let senders = state.senders.lock().unwrap();
    let mut dispatched = 0_usize;

    if req.target == "ALL" {
        for tx in senders.values() {
            if tx.send(payload.clone()).is_ok() {
                dispatched += 1;
            }
        }
    } else if let Some(tx) = senders.get(&req.target) {
        if tx.send(payload).is_ok() {
            dispatched = 1;
        }
    } else {
        return (
            StatusCode::NOT_FOUND,
            format!("Khong tim thay Worker '{}'", req.target),
        )
            .into_response();
    }

    println!("[MASTER] Da gui task {task_id} ('{cmd}') toi {dispatched} worker.");
    (
        StatusCode::OK,
        format!("Da gui {task_id} toi {dispatched} worker"),
    )
        .into_response()
}

// [M] Xác thực API Key của Worker trước khi chấp nhận kết nối WebSocket
async fn worker_ws_handler(
    State(state): State<MasterState>,
    Query(auth): Query<AuthQuery>,
    ws: WebSocketUpgrade,
) -> impl IntoResponse {
    if !is_valid_key(&state, &auth) {
        eprintln!("[MASTER] Tu choi 1 Worker ket noi sai API Key!");
        return (StatusCode::UNAUTHORIZED, "Sai API Key").into_response();
    }
    ws.on_upgrade(move |socket| handle_worker_socket(socket, state))
}

async fn handle_worker_socket(socket: WebSocket, state: MasterState) {
    let (mut ws_tx, mut ws_rx) = socket.split();
    let (tx, mut rx) = mpsc::unbounded_channel::<String>();

    let send_task = tokio::spawn(async move {
        while let Some(text) = rx.recv().await {
            if ws_tx.send(AxumMsg::Text(text)).await.is_err() {
                break;
            }
        }
    });

    let mut current_worker_id: Option<String> = None;

    while let Some(Ok(msg)) = ws_rx.next().await {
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
                        state
                            .senders
                            .lock()
                            .unwrap()
                            .insert(worker_id.clone(), tx.clone());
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
                Ok(WorkerMessage::TaskOutput {
                    task_id,
                    worker_id,
                    cmd,
                    exit_code,
                    stdout,
                    stderr,
                }) => {
                    println!(
                        "[MASTER] Nhan ket qua {task_id} tu '{worker_id}' (exit={exit_code})"
                    );
                    let mut out = state.outputs.lock().unwrap();
                    out.push(TaskResult {
                        task_id,
                        worker_id,
                        cmd,
                        exit_code,
                        stdout,
                        stderr,
                        timestamp: now_secs(),
                    });
                    if out.len() > 30 {
                        out.remove(0);
                    }
                }
                Err(e) => eprintln!("[MASTER] Goi tin loi tu worker: {e}"),
            }
        }
    }

    send_task.abort();
    if let Some(id) = current_worker_id {
        state.workers.lock().unwrap().remove(&id);
        state.senders.lock().unwrap().remove(&id);
        println!("[MASTER] Worker '{id}' da ngat ket noi.");
    }
}

async fn run_master(port: u16, api_key: String) {
    let state = MasterState {
        workers: Arc::new(Mutex::new(HashMap::new())),
        senders: Arc::new(Mutex::new(HashMap::new())),
        outputs: Arc::new(Mutex::new(Vec::new())),
        next_task_id: Arc::new(AtomicU64::new(1)),
        api_key: api_key.clone(), // [M]
    };

    let app = Router::new()
        .route("/", get(index_handler))
        .route("/api/workers", get(list_workers_handler))
        .route("/api/outputs", get(list_outputs_handler))
        .route("/api/exec", post(exec_task_handler))
        .route("/ws/worker", get(worker_ws_handler))
        .with_state(state);

    let bind_addr = format!("0.0.0.0:{port}");
    let listener = tokio::net::TcpListener::bind(&bind_addr)
        .await
        .expect("Khong mo duoc cong Master");

    println!("[MASTER] Dashboard dang chay tai: http://127.0.0.1:{port}");
    println!("[MASTER] Worker ket noi vao:      ws://127.0.0.1:{port}/ws/worker");
    println!("[MASTER] API Key bao mat:         {api_key} (doi bang: $env:FLEET_KEY=\"...\")"); // [M]
    axum::serve(listener, app).await.unwrap();
}

// --- PHÍA WORKER AGENT (AUTO-RECONNECT + API KEY) ---

fn run_local_command(cmd: &str) -> (i32, String, String) {
    let res = if cfg!(target_os = "windows") {
        Command::new("cmd").args(["/C", cmd]).output()
    } else {
        Command::new("sh").args(["-c", cmd]).output()
    };

    match res {
        Ok(out) => (
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        ),
        Err(e) => (-1, String::new(), format!("Loi thuc thi: {e}")),
    }
}

// [M] Vòng lặp vô hạn tự động kết nối lại mỗi 3 giây khi rớt mạng hoặc Master khởi động lại
async fn run_worker(master_url: String, worker_id: String, api_key: String) {
    // Gắn ?key=... vào URL nếu người dùng chưa truyền sẵn
    let connect_url = if master_url.contains("key=") {
        master_url
    } else if master_url.contains('?') {
        format!("{master_url}&key={api_key}")
    } else {
        format!("{master_url}?key={api_key}")
    };

    loop {
        println!("[WORKER '{worker_id}'] Dang ket noi toi Master...");

        let ws_stream = match connect_async(&connect_url).await {
            Ok((stream, _)) => stream,
            Err(e) => {
                eprintln!("[WORKER '{worker_id}'] Ket noi that bai ({e}). Thu lai sau 3s...");
                tokio::time::sleep(Duration::from_secs(3)).await;
                continue;
            }
        };

        println!("[WORKER '{worker_id}'] Da ket noi thanh cong! San sang nhan lenh...");
        let (mut ws_write, mut ws_read) = ws_stream.split();
        let (out_tx, mut out_rx) = mpsc::unbounded_channel::<String>();

        let writer_task = tokio::spawn(async move {
            while let Some(json) = out_rx.recv().await {
                if ws_write.send(ClientMsg::Text(json)).await.is_err() {
                    break;
                }
            }
        });

        let hb_tx = out_tx.clone();
        let hb_id = worker_id.clone();
        let hb_task = tokio::spawn(async move {
            let mut sys = System::new_all();
            let os_name = format!("{} ({})", env::consts::OS, env::consts::ARCH);
            loop {
                sys.refresh_cpu_usage();
                sys.refresh_memory();
                let msg = WorkerMessage::Heartbeat {
                    worker_id: hb_id.clone(),
                    os: os_name.clone(),
                    cpu_percent: sys.global_cpu_usage(),
                    ram_used_gb: sys.used_memory() as f64 / 1_073_741_824.0,
                    ram_total_gb: sys.total_memory() as f64 / 1_073_741_824.0,
                };
                if hb_tx.send(serde_json::to_string(&msg).unwrap()).is_err() {
                    break;
                }
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        });

        while let Some(Ok(msg)) = ws_read.next().await {
            if let ClientMsg::Text(txt) = msg {
                if let Ok(MasterCommand::ExecTask { task_id, cmd }) =
                    serde_json::from_str::<MasterCommand>(&txt)
                {
                    println!("[WORKER '{worker_id}'] Nhan task {task_id}: '{cmd}'");
                    let tx_reply = out_tx.clone();
                    let wid = worker_id.clone();
                    tokio::spawn(async move {
                        let cmd_clone = cmd.clone();
                        let (exit_code, stdout, stderr) =
                            tokio::task::spawn_blocking(move || run_local_command(&cmd_clone))
                                .await
                                .unwrap_or((-1, String::new(), "Loi luong".into()));

                        let reply = WorkerMessage::TaskOutput {
                            task_id,
                            worker_id: wid,
                            cmd,
                            exit_code,
                            stdout,
                            stderr,
                        };
                        let _ = tx_reply.send(serde_json::to_string(&reply).unwrap());
                    });
                }
            }
        }

        hb_task.abort();
        writer_task.abort();
        eprintln!("[WORKER '{worker_id}'] Mat ket noi voi Master. Tu dong ket noi lai sau 3s...");
        tokio::time::sleep(Duration::from_secs(3)).await;
    }
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = env::args().collect();
    // [M] Đọc API Key từ biến môi trường FLEET_KEY (mặc định "fleet-2026")
    let api_key = env::var("FLEET_KEY").unwrap_or_else(|_| "fleet-2026".into());

    match args.get(1).map(String::as_str) {
        Some("master") => {
            let port = args
                .get(2)
                .and_then(|s| s.parse::<u16>().ok())
                .unwrap_or(8095);
            run_master(port, api_key).await;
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
            run_worker(url, name, api_key).await;
        }
        _ => {
            eprintln!("Cach dung:");
            eprintln!("  Chay Master: cargo run -- master [port]");
            eprintln!("  Chay Worker: cargo run -- worker [ws://IP:PORT/ws/worker] [ten_worker]");
            eprintln!("  Doi API Key: $env:FLEET_KEY=\"mat_khau_cua_ban\"");
        }
    }
}

// 2. Chạy và kiểm tra
// Test Auto-Reconnect: Chạy Worker trước khi bật Master:

// PowerShell


// $env:FLEET_KEY="secret-2026"
// cargo run -- worker ws://127.0.0.1:8095/ws/worker win-pc-01
// Worker sẽ báo lỗi kết nối và tự thử lại mỗi 3 giây.

// Bật Master ở cửa sổ khác cùng FLEET_KEY:

// PowerShell


// $env:FLEET_KEY="secret-2026"
// cargo run -- master 8095
// Trong vòng 3 giây, Worker tự kết nối lại thành công mà không cần khởi động lại.

// Test bảo mật: Mở [http://127.0.0.1:8095](http://127.0.0.1:8095), thử nhập sai Key → báo Sai API Key; nhập đúng secret-2026 → mở khóa Dashboard và chạy lệnh từ xa bình thường.

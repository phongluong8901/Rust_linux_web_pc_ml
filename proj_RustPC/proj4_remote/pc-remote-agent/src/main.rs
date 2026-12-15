// Sang Bước 3 (bước cuối của pc-remote-agent): thêm chạy lệnh hệ thống từ xa (Remote Shell) qua POST /api/exec và bảo mật bằng mã PIN cho toàn bộ API & WebSocket (/api/stats, /api/screen, /api/exec, /ws) để chặn người lạ trong cùng mạng Wi-Fi.

use axum::{
    extract::{
        ws::{Message, WebSocket, WebSocketUpgrade},
        Query, State, // [M] Thêm Query để đọc tham số ?pin=... xác thực
    },
    http::{header, StatusCode},
    response::{Html, IntoResponse},
    routing::{get, post}, // [M] Thêm post cho endpoint chạy lệnh /api/exec
    Json, Router,
};
use enigo::{Button, Coordinate, Direction, Enigo, Key, Keyboard, Mouse, Settings};
use image::{codecs::jpeg::JpegEncoder, DynamicImage};
use serde::{Deserialize, Serialize};
use std::env;              // [M] Đọc mã PIN tùy chỉnh từ biến môi trường REMOTE_PIN
use std::net::UdpSocket;
use std::process::Command; // [M] Thực thi lệnh hệ thống (cmd /C trên Windows, sh -c trên Linux)
use std::sync::{Arc, Mutex};
use sysinfo::System;
use xcap::Monitor;

#[derive(Clone)]
struct AppState {
    sys: Arc<Mutex<System>>,
    pin: String, // [M] Mã PIN bảo vệ agent
}

// [M] Tham số xác thực truyền qua URL (?pin=...)
#[derive(Deserialize)]
struct AuthQuery {
    pin: Option<String>,
}

#[derive(Serialize)]
struct StatsResponse {
    cpu_percent: f32,
    ram_used_gb: f64,
    ram_total_gb: f64,
    ram_percent: f64,
}

// [M] Request & Response cho Remote Shell (POST /api/exec)
#[derive(Deserialize)]
struct ExecRequest {
    cmd: String,
}

#[derive(Serialize)]
struct ExecResponse {
    ok: bool,
    exit_code: i32,
    stdout: String,
    stderr: String,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type")]
enum ControlCommand {
    MouseClick {
        rx: f64,
        ry: f64,
        button: String,
    },
    TypeText {
        text: String,
    },
    SpecialKey {
        key: String,
    },
}

const DASHBOARD_HTML: &str = r#"<!DOCTYPE html>
<html lang="vi">
<head>
  <meta charset="UTF-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1.0" />
  <title>PC Remote Agent (RustPC)</title>
  <style>
    body { margin: 0; font-family: system-ui, sans-serif; background: #12141a; color: #e6e9ef; }
    header { padding: 10px 16px; background: #1c202a; display: flex; flex-wrap: wrap; gap: 10px; align-items: center; justify-content: space-between; border-bottom: 1px solid #2b3140; }
    .metrics { display: flex; gap: 10px; font-weight: 600; flex-wrap: wrap; }
    .badge { background: #262c3a; padding: 6px 10px; border-radius: 8px; font-size: 14px; }
    .controls { display: flex; gap: 8px; align-items: center; flex-wrap: wrap; }
    button { background: #00a8e8; color: #09131a; border: none; padding: 7px 12px; border-radius: 6px; font-weight: 700; cursor: pointer; }
    button.paused { background: #f59e0b; }
    button.secondary { background: #2b3140; color: #e6e9ef; }
    .toolbar { padding: 8px 16px; background: #171a22; display: flex; gap: 8px; flex-wrap: wrap; align-items: center; border-bottom: 1px solid #2b3140; }
    input[type="text"], input[type="password"] { padding: 7px 10px; border-radius: 6px; border: 1px solid #363e52; background: #0f1117; color: #fff; }
    .grow { flex: 1; min-width: 180px; }
    main { padding: 10px; display: flex; justify-content: center; }
    #screen { max-width: 100%; max-height: 62vh; border: 2px solid #2b3140; border-radius: 8px; background: #000; cursor: crosshair; }
    .shell-box { margin: 0 16px 16px; padding: 12px; background: #171a22; border: 1px solid #2b3140; border-radius: 8px; }
    .shell-row { display: flex; gap: 8px; margin-bottom: 8px; }
    #shellOut { margin: 0; padding: 10px; background: #0b0d12; border-radius: 6px; max-height: 180px; overflow: auto; font-family: Consolas, monospace; font-size: 13px; white-space: pre-wrap; color: #a7f3d0; }
  </style>
</head>
<body>
  <header>
    <div class="metrics">
      <div class="badge">CPU: <span id="cpu">--</span>%</div>
      <div class="badge">RAM: <span id="ram">--</span></div>
      <div class="badge">WS: <span id="wsStatus">Chua nhap PIN</span></div>
    </div>
    <!-- [M] Ô nhập mã PIN bảo mật -->
    <div class="controls">
      <input id="pinInput" type="password" placeholder="Ma PIN..." style="width: 110px;" onkeydown="if(event.key==='Enter') applyPin()" />
      <button onclick="applyPin()">Ket noi</button>
      <button id="toggleBtn" onclick="toggleLive()">Tam dung</button>
    </div>
  </header>

  <div class="toolbar">
    <input id="textInput" class="grow" type="text" placeholder="Nhap chu de go tren PC..." onkeydown="if(event.key==='Enter') sendText()" />
    <button onclick="sendText()">Gui Chu</button>
    <button class="secondary" onclick="sendKey('Enter')">Enter</button>
    <button class="secondary" onclick="sendKey('Backspace')">Backspace</button>
    <button class="secondary" onclick="sendKey('Escape')">Esc</button>
    <button class="secondary" onclick="sendKey('Tab')">Tab</button>
  </div>

  <main>
    <img id="screen" alt="Nhap ma PIN de xem man hinh live" title="Click trai/phai hoac double-click de dieu khien PC" />
  </main>

  <!-- [M] Khung Remote Shell chạy lệnh hệ thống từ xa -->
  <section class="shell-box">
    <div class="shell-row">
      <input id="cmdInput" class="grow" type="text" placeholder="Nhap lenh he thong (vd: whoami, ipconfig, dir)..." onkeydown="if(event.key==='Enter') runShell()" />
      <button onclick="runShell()">Chay Lenh</button>
    </div>
    <pre id="shellOut">(Ket qua lenh se hien thi tai day...)</pre>
  </section>

  <script>
    let live = true;
    let currentPin = localStorage.getItem('remote_pin') || '';
    const img = document.getElementById('screen');
    const toggleBtn = document.getElementById('toggleBtn');
    const wsStatus = document.getElementById('wsStatus');
    const pinInput = document.getElementById('pinInput');
    pinInput.value = currentPin;

    const wsProto = location.protocol === 'https:' ? 'wss:' : 'ws:';
    let ws = null;

    // [M] Lưu PIN và khởi động lại toàn bộ kết nối (WS + Screen + Stats)
    function applyPin() {
      currentPin = pinInput.value.trim();
      localStorage.setItem('remote_pin', currentPin);
      if (ws) ws.close();
      connectWs();
      refreshStats();
      if (live) refreshScreen();
    }

    function connectWs() {
      if (!currentPin) {
        wsStatus.textContent = 'Can nhap PIN';
        wsStatus.style.color = '#fbbf24';
        return;
      }
      ws = new WebSocket(`${wsProto}//${location.host}/ws?pin=${encodeURIComponent(currentPin)}`);
      ws.onopen = () => { wsStatus.textContent = 'Da ket noi'; wsStatus.style.color = '#4ade80'; };
      ws.onclose = () => {
        wsStatus.textContent = 'Ngat ket noi / Sai PIN';
        wsStatus.style.color = '#f87171';
      };
    }

    function sendCmd(obj) {
      if (ws && ws.readyState === WebSocket.OPEN) {
        ws.send(JSON.stringify(obj));
      }
    }

    function handleMouse(ev, btnType) {
      const rect = img.getBoundingClientRect();
      const rx = (ev.clientX - rect.left) / rect.width;
      const ry = (ev.clientY - rect.top) / rect.height;
      sendCmd({ type: 'MouseClick', rx, ry, button: btnType });
    }
    img.addEventListener('click', (ev) => handleMouse(ev, 'left'));
    img.addEventListener('dblclick', (ev) => handleMouse(ev, 'double'));
    img.addEventListener('contextmenu', (ev) => {
      ev.preventDefault();
      handleMouse(ev, 'right');
    });

    function sendText() {
      const input = document.getElementById('textInput');
      if (!input.value) return;
      sendCmd({ type: 'TypeText', text: input.value });
      input.value = '';
    }

    function sendKey(key) {
      sendCmd({ type: 'SpecialKey', key });
    }

    // [M] Gửi lệnh hệ thống lên POST /api/exec
    async function runShell() {
      const input = document.getElementById('cmdInput');
      const out = document.getElementById('shellOut');
      const cmd = input.value.trim();
      if (!cmd || !currentPin) return;

      out.textContent = `> ${cmd}\nDang thuc thi...`;
      try {
        const res = await fetch(`/api/exec?pin=${encodeURIComponent(currentPin)}`, {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ cmd }),
        });
        if (!res.ok) {
          out.textContent = `[LOI ${res.status}] ${await res.text()}`;
          return;
        }
        const data = await res.json();
        const body = [data.stdout, data.stderr].filter(Boolean).join('\n');
        out.textContent = `> ${cmd} (exit=${data.exit_code})\n${body || '(Khong co output)'}`;
      } catch (e) {
        out.textContent = `[LOI] ${e}`;
      }
    }

    function toggleLive() {
      live = !live;
      toggleBtn.textContent = live ? 'Tam dung' : 'Tiep tuc';
      toggleBtn.classList.toggle('paused', !live);
      if (live) refreshScreen();
    }

    function refreshScreen() {
      if (!live || !currentPin) return;
      img.src = `/api/screen?pin=${encodeURIComponent(currentPin)}&t=${Date.now()}`;
    }
    img.onload = () => setTimeout(refreshScreen, 400);
    img.onerror = () => setTimeout(refreshScreen, 1500);

    async function refreshStats() {
      if (!currentPin) return;
      try {
        const res = await fetch(`/api/stats?pin=${encodeURIComponent(currentPin)}`);
        if (!res.ok) return;
        const data = await res.json();
        document.getElementById('cpu').textContent = data.cpu_percent.toFixed(1);
        document.getElementById('ram').textContent =
          `${data.ram_used_gb.toFixed(2)} / ${data.ram_total_gb.toFixed(2)} GB (${data.ram_percent.toFixed(1)}%)`;
      } catch (e) {
        console.error(e);
      }
    }

    if (currentPin) applyPin();
    setInterval(refreshStats, 1000);
  </script>
</body>
</html>
"#;

// [M] Hàm kiểm tra mã PIN dùng chung cho mọi endpoint
fn is_valid_pin(state: &AppState, auth: &AuthQuery) -> bool {
    auth.pin.as_deref() == Some(state.pin.as_str())
}

fn detect_local_ip() -> String {
    let Ok(socket) = UdpSocket::bind("0.0.0.0:0") else {
        return "127.0.0.1".into();
    };
    if socket.connect("8.8.8.8:80").is_ok() {
        if let Ok(addr) = socket.local_addr() {
            return addr.ip().to_string();
        }
    }
    "127.0.0.1".into()
}

fn capture_screen_jpeg() -> Result<Vec<u8>, String> {
    let monitors = Monitor::all().map_err(|e| e.to_string())?;
    let target = monitors
        .iter()
        .find(|m| m.is_primary())
        .or_else(|| monitors.first())
        .ok_or_else(|| "Khong tim thay man hinh nao".to_string())?;

    let rgba = target.capture_image().map_err(|e| e.to_string())?;
    let rgb = DynamicImage::ImageRgba8(rgba).to_rgb8();

    let mut jpeg_bytes = Vec::new();
    let mut encoder = JpegEncoder::new_with_quality(&mut jpeg_bytes, 65);
    encoder.encode_image(&rgb).map_err(|e| e.to_string())?;

    Ok(jpeg_bytes)
}

fn execute_control(cmd: ControlCommand) -> Result<(), String> {
    let mut enigo = Enigo::new(&Settings::default()).map_err(|e| e.to_string())?;

    match cmd {
        ControlCommand::MouseClick { rx, ry, button } => {
            let monitors = Monitor::all().map_err(|e| e.to_string())?;
            let target = monitors
                .iter()
                .find(|m| m.is_primary())
                .or_else(|| monitors.first())
                .ok_or_else(|| "Khong tim thay man hinh".to_string())?;

            let x = target.x() + (rx.clamp(0.0, 1.0) * target.width() as f64).round() as i32;
            let y = target.y() + (ry.clamp(0.0, 1.0) * target.height() as f64).round() as i32;

            enigo
                .move_mouse(x, y, Coordinate::Abs)
                .map_err(|e| e.to_string())?;

            match button.as_str() {
                "right" => enigo
                    .button(Button::Right, Direction::Click)
                    .map_err(|e| e.to_string())?,
                "double" => {
                    enigo
                        .button(Button::Left, Direction::Click)
                        .map_err(|e| e.to_string())?;
                    enigo
                        .button(Button::Left, Direction::Click)
                        .map_err(|e| e.to_string())?;
                }
                _ => enigo
                    .button(Button::Left, Direction::Click)
                    .map_err(|e| e.to_string())?,
            }
            println!("[WS] Mouse {button} tai ({x}, {y})");
        }
        ControlCommand::TypeText { text } => {
            enigo.text(&text).map_err(|e| e.to_string())?;
            println!("[WS] TypeText: '{text}'");
        }
        ControlCommand::SpecialKey { key } => {
            let k = match key.as_str() {
                "Enter" => Key::Return,
                "Backspace" => Key::Backspace,
                "Escape" => Key::Escape,
                "Tab" => Key::Tab,
                _ => return Ok(()),
            };
            enigo.key(k, Direction::Click).map_err(|e| e.to_string())?;
            println!("[WS] SpecialKey: {key}");
        }
    }

    Ok(())
}

// [M] Thực thi lệnh shell hệ thống (cmd /C trên Windows, sh -c trên Linux/macOS)
fn run_system_command(cmd: &str) -> Result<ExecResponse, String> {
    let output = if cfg!(target_os = "windows") {
        Command::new("cmd").args(["/C", cmd]).output()
    } else {
        Command::new("sh").args(["-c", cmd]).output()
    }
    .map_err(|e| e.to_string())?;

    Ok(ExecResponse {
        ok: output.status.success(),
        exit_code: output.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    })
}

// [M] Kiểm tra PIN trước khi nâng cấp WebSocket
async fn ws_handler(
    State(state): State<AppState>,
    Query(auth): Query<AuthQuery>,
    ws: WebSocketUpgrade,
) -> impl IntoResponse {
    if !is_valid_pin(&state, &auth) {
        return (StatusCode::UNAUTHORIZED, "Sai ma PIN").into_response();
    }
    ws.on_upgrade(handle_socket)
}

async fn handle_socket(mut socket: WebSocket) {
    println!("[WS] Client da ket noi dieu khien.");
    while let Some(Ok(msg)) = socket.recv().await {
        if let Message::Text(txt) = msg {
            match serde_json::from_str::<ControlCommand>(&txt) {
                Ok(cmd) => {
                    let _ = tokio::task::spawn_blocking(move || {
                        if let Err(e) = execute_control(cmd) {
                            eprintln!("[LOI ENIGO] {e}");
                        }
                    })
                    .await;
                }
                Err(e) => eprintln!("[LOI WS JSON] {e}"),
            }
        }
    }
    println!("[WS] Client da ngat ket noi.");
}

async fn index_handler() -> Html<&'static str> {
    Html(DASHBOARD_HTML)
}

async fn stats_handler(
    State(state): State<AppState>,
    Query(auth): Query<AuthQuery>, // [M]
) -> impl IntoResponse {
    if !is_valid_pin(&state, &auth) {
        return (StatusCode::UNAUTHORIZED, "Sai ma PIN").into_response();
    }

    let mut sys = state.sys.lock().unwrap();
    sys.refresh_cpu_usage();
    sys.refresh_memory();

    let cpu_percent = sys.global_cpu_usage();
    let used_bytes = sys.used_memory();
    let total_bytes = sys.total_memory().max(1);

    let ram_used_gb = used_bytes as f64 / 1_073_741_824.0;
    let ram_total_gb = total_bytes as f64 / 1_073_741_824.0;
    let ram_percent = (used_bytes as f64 / total_bytes as f64) * 100.0;

    Json(StatsResponse {
        cpu_percent,
        ram_used_gb,
        ram_total_gb,
        ram_percent,
    })
    .into_response()
}

async fn screen_handler(
    State(state): State<AppState>, // [M]
    Query(auth): Query<AuthQuery>, // [M]
) -> impl IntoResponse {
    if !is_valid_pin(&state, &auth) {
        return (StatusCode::UNAUTHORIZED, "Sai ma PIN").into_response();
    }

    match tokio::task::spawn_blocking(capture_screen_jpeg).await {
        Ok(Ok(bytes)) => (
            [
                (header::CONTENT_TYPE, "image/jpeg"),
                (header::CACHE_CONTROL, "no-store"),
            ],
            bytes,
        )
            .into_response(),
        Ok(Err(e)) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Loi chup man hinh: {e}"),
        )
            .into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Loi luong: {e}"),
        )
            .into_response(),
    }
}

// [M] Endpoint POST /api/exec -> Chạy lệnh hệ thống từ xa (có kiểm tra PIN)
async fn exec_handler(
    State(state): State<AppState>,
    Query(auth): Query<AuthQuery>,
    Json(req): Json<ExecRequest>,
) -> impl IntoResponse {
    if !is_valid_pin(&state, &auth) {
        return (StatusCode::UNAUTHORIZED, "Sai ma PIN").into_response();
    }

    let cmd = req.cmd.trim().to_string();
    if cmd.is_empty() {
        return (StatusCode::BAD_REQUEST, "Lenh khong duoc rong").into_response();
    }

    println!("[EXEC] Dang chay lenh: '{cmd}'");
    match tokio::task::spawn_blocking(move || run_system_command(&cmd)).await {
        Ok(Ok(res)) => Json(res).into_response(),
        Ok(Err(e)) => (StatusCode::INTERNAL_SERVER_ERROR, format!("Loi chay lenh: {e}")).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, format!("Loi luong: {e}")).into_response(),
    }
}

#[tokio::main]
async fn main() {
    // [M] Lấy mã PIN từ biến môi trường REMOTE_PIN (mặc định "123456")
    let pin = env::var("REMOTE_PIN").unwrap_or_else(|_| "123456".into());

    let state = AppState {
        sys: Arc::new(Mutex::new(System::new_all())),
        pin: pin.clone(), // [M]
    };

    let app = Router::new()
        .route("/", get(index_handler))
        .route("/api/stats", get(stats_handler))
        .route("/api/screen", get(screen_handler))
        .route("/api/exec", post(exec_handler)) // [M] Đăng ký route Remote Shell
        .route("/ws", get(ws_handler))
        .with_state(state);

    let port = 8090;
    let bind_addr = format!("0.0.0.0:{port}");
    let local_ip = detect_local_ip();

    let listener = tokio::net::TcpListener::bind(&bind_addr)
        .await
        .expect("Khong mo duoc cong 8090");

    println!("[pc-remote-agent] Dang chay tai:");
    println!("  - Tren may nay:        http://127.0.0.1:{port}");
    println!("  - Tren dien thoai/LAN: http://{local_ip}:{port}");
    println!("  - Ma PIN bao mat:      {pin} (doi bang: $env:REMOTE_PIN=\"...\")"); // [M]

    axum::serve(listener, app).await.unwrap();
}

// 2. Chạy và kiểm tra
// PowerShell


// # Chạy với mã PIN mặc định (123456) hoặc tự đặt PIN riêng:
// $env:REMOTE_PIN="2026"
// cargo run
// Mở [http://127.0.0.1:8090](http://127.0.0.1:8090) (hoặc link LAN trên điện thoại): nếu chưa nhập PIN hoặc nhập sai, màn hình và WebSocket sẽ bị chặn (401 Unauthorized).

// Nhập mã PIN 2026 vào góc trên-phải rồi bấm Ket noi → màn hình live, CPU/RAM và điều khiển chuột/phím lập tức hoạt động.

// Kéo xuống khung Remote Shell bên dưới, gõ thử whoami, ipconfig hoặc dir rồi bấm Chay Lenh để xem kết quả trả về trực tiếp từ PC.

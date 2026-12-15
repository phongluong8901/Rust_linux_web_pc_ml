// Sang Bước 2 của pc-remote-agent: tích hợp WebSocket + enigo để click chuột trực tiếp lên ảnh màn hình từ trình duyệt/điện thoại (chuột trái, chuột phải, double-click) và gõ chữ / bấm phím đặc biệt (Enter, Backspace, Esc) từ xa theo thời gian thực.

use axum::{
    extract::{
        ws::{Message, WebSocket, WebSocketUpgrade}, // [M] Xử lý kết nối WebSocket
        State,
    },
    http::{header, StatusCode},
    response::{Html, IntoResponse},
    routing::get,
    Json, Router,
};
use enigo::{Button, Coordinate, Direction, Enigo, Key, Keyboard, Mouse, Settings}; // [M] Điều khiển chuột & phím
use image::{codecs::jpeg::JpegEncoder, DynamicImage};
use serde::{Deserialize, Serialize}; // [M] Thêm Deserialize để đọc lệnh JSON từ trình duyệt
use std::net::UdpSocket;
use std::sync::{Arc, Mutex};
use sysinfo::System;
use xcap::Monitor;

#[derive(Clone)]
struct AppState {
    sys: Arc<Mutex<System>>,
}

#[derive(Serialize)]
struct StatsResponse {
    cpu_percent: f32,
    ram_used_gb: f64,
    ram_total_gb: f64,
    ram_percent: f64,
}

// [M] Các lệnh điều khiển nhận từ trình duyệt qua WebSocket (dạng JSON)
#[derive(Debug, Deserialize)]
#[serde(tag = "type")]
enum ControlCommand {
    // Tọa độ chuẩn hóa rx, ry trong khoảng 0.0..=1.0 theo tỉ lệ ảnh màn hình
    MouseClick {
        rx: f64,
        ry: f64,
        button: String, // "left" | "right" | "double"
    },
    TypeText {
        text: String,
    },
    SpecialKey {
        key: String, // "Enter" | "Backspace" | "Escape" | "Tab"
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
    header { padding: 10px 16px; background: #1c202a; display: flex; flex-wrap: wrap; gap: 12px; align-items: center; justify-content: space-between; border-bottom: 1px solid #2b3140; }
    .metrics { display: flex; gap: 10px; font-weight: 600; flex-wrap: wrap; }
    .badge { background: #262c3a; padding: 6px 10px; border-radius: 8px; font-size: 14px; }
    .controls { display: flex; gap: 8px; align-items: center; flex-wrap: wrap; }
    button { background: #00a8e8; color: #09131a; border: none; padding: 7px 12px; border-radius: 6px; font-weight: 700; cursor: pointer; }
    button.paused { background: #f59e0b; }
    button.secondary { background: #2b3140; color: #e6e9ef; }
    .toolbar { padding: 8px 16px; background: #171a22; display: flex; gap: 8px; flex-wrap: wrap; align-items: center; border-bottom: 1px solid #2b3140; }
    input[type="text"] { flex: 1; min-width: 180px; padding: 7px 10px; border-radius: 6px; border: 1px solid #363e52; background: #0f1117; color: #fff; }
    main { padding: 10px; display: flex; justify-content: center; }
    #screen { max-width: 100%; max-height: 75vh; border: 2px solid #2b3140; border-radius: 8px; background: #000; cursor: crosshair; }
  </style>
</head>
<body>
  <header>
    <div class="metrics">
      <div class="badge">CPU: <span id="cpu">--</span>%</div>
      <div class="badge">RAM: <span id="ram">--</span></div>
      <div class="badge">WS: <span id="wsStatus">Dang ket noi...</span></div>
    </div>
    <div class="controls">
      <button id="toggleBtn" onclick="toggleLive()">Tam dung</button>
    </div>
  </header>

  <!-- [M] Thanh gõ chữ & phím đặc biệt gửi qua WebSocket -->
  <div class="toolbar">
    <input id="textInput" type="text" placeholder="Nhap chu de go tren PC..." onkeydown="if(event.key==='Enter') sendText()" />
    <button onclick="sendText()">Gui Chu</button>
    <button class="secondary" onclick="sendKey('Enter')">Enter</button>
    <button class="secondary" onclick="sendKey('Backspace')">Backspace</button>
    <button class="secondary" onclick="sendKey('Escape')">Esc</button>
    <button class="secondary" onclick="sendKey('Tab')">Tab</button>
  </div>

  <main>
    <img id="screen" src="/api/screen" alt="Live Screen" title="Click trai/phai hoac double-click de dieu khien PC" />
  </main>

  <script>
    let live = true;
    const img = document.getElementById('screen');
    const toggleBtn = document.getElementById('toggleBtn');
    const wsStatus = document.getElementById('wsStatus');

    // [M] Kết nối WebSocket điều khiển thời gian thực
    const wsProto = location.protocol === 'https:' ? 'wss:' : 'ws:';
    let ws;
    function connectWs() {
      ws = new WebSocket(`${wsProto}//${location.host}/ws`);
      ws.onopen = () => { wsStatus.textContent = 'Da ket noi'; wsStatus.style.color = '#4ade80'; };
      ws.onclose = () => {
        wsStatus.textContent = 'Mat ket noi (thu lai...)';
        wsStatus.style.color = '#f87171';
        setTimeout(connectWs, 1500);
      };
    }
    connectWs();

    function sendCmd(obj) {
      if (ws && ws.readyState === WebSocket.OPEN) {
        ws.send(JSON.stringify(obj));
      }
    }

    // [M] Quy đổi vị trí click trên ảnh sang tỉ lệ 0.0..1.0 rồi gửi lên PC
    function handleMouse(ev, btnType) {
      const rect = img.getBoundingClientRect();
      const rx = (ev.clientX - rect.left) / rect.width;
      const ry = (ev.clientY - rect.top) / rect.height;
      sendCmd({ type: 'MouseClick', rx, ry, button: btnType });
    }
    img.addEventListener('click', (ev) => handleMouse(ev, 'left'));
    img.addEventListener('dblclick', (ev) => handleMouse(ev, 'double'));
    img.addEventListener('contextmenu', (ev) => {
      ev.preventDefault(); // Chặn menu chuột phải mặc định của trình duyệt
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

    function toggleLive() {
      live = !live;
      toggleBtn.textContent = live ? 'Tam dung' : 'Tiep tuc';
      toggleBtn.classList.toggle('paused', !live);
      if (live) refreshScreen();
    }

    function refreshScreen() {
      if (!live) return;
      img.src = '/api/screen?t=' + Date.now();
    }
    img.onload = () => setTimeout(refreshScreen, 400);
    img.onerror = () => setTimeout(refreshScreen, 1000);

    async function refreshStats() {
      try {
        const res = await fetch('/api/stats');
        const data = await res.json();
        document.getElementById('cpu').textContent = data.cpu_percent.toFixed(1);
        document.getElementById('ram').textContent =
          `${data.ram_used_gb.toFixed(2)} / ${data.ram_total_gb.toFixed(2)} GB (${data.ram_percent.toFixed(1)}%)`;
      } catch (e) {
        console.error(e);
      }
    }
    refreshStats();
    setInterval(refreshStats, 1000);
  </script>
</body>
</html>
"#;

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

// [M] Thực thi lệnh chuột/bàn phím trên PC bằng enigo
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

            // Quy đổi tỉ lệ 0.0..1.0 sang tọa độ pixel thực tế của màn hình chính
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

// [M] Route GET /ws -> Nâng cấp kết nối HTTP sang WebSocket
async fn ws_handler(ws: WebSocketUpgrade) -> impl IntoResponse {
    ws.on_upgrade(handle_socket)
}

// [M] Vòng lặp nhận lệnh điều khiển JSON từ WebSocket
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

async fn stats_handler(State(state): State<AppState>) -> Json<StatsResponse> {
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
}

async fn screen_handler() -> impl IntoResponse {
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

#[tokio::main]
async fn main() {
    let state = AppState {
        sys: Arc::new(Mutex::new(System::new_all())),
    };

    let app = Router::new()
        .route("/", get(index_handler))
        .route("/api/stats", get(stats_handler))
        .route("/api/screen", get(screen_handler))
        .route("/ws", get(ws_handler)) // [M] Đăng ký endpoint WebSocket điều khiển
        .with_state(state);

    let port = 8090; // [M] Dùng cổng 8090 tránh đụng cổng 8080
    let bind_addr = format!("0.0.0.0:{port}");
    let local_ip = detect_local_ip();

    let listener = tokio::net::TcpListener::bind(&bind_addr)
        .await
        .expect("Khong mo duoc cong 8090");

    println!("[pc-remote-agent] Dang chay tai:");
    println!("  - Tren may nay:        http://127.0.0.1:{port}");
    println!("  - Tren dien thoai/LAN: http://{local_ip}:{port}");

    axum::serve(listener, app).await.unwrap();
}

// 3. Chạy và kiểm tra
// PowerShell


// cargo run
// Mở http://<IP_LAN>:8090 trên điện thoại (hoặc [http://127.0.0.1:8090](http://127.0.0.1:8090) trên PC): thấy chữ WS: Da ket noi màu xanh lá.

// Chạm/click trực tiếp lên ảnh màn hình để điều khiển chuột PC, hoặc nhập chữ vào ô phía trên rồi bấm Gui Chu / Enter để gõ từ xa.

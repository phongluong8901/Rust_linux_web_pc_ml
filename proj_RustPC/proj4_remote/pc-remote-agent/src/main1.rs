// --- 1. IMPORT CÁC THƯ VIỆN CẦN THIẾT ---
use axum::{
    extract::State,                              // Lấy trạng thái dùng chung (AppState) trong từng handler
    http::{header, StatusCode},                  // Thiết lập Content-Type (image/jpeg) và mã lỗi HTTP
    response::{Html, IntoResponse},              // Trả về trang HTML hoặc phản hồi HTTP tùy biến
    routing::get,                                // Định nghĩa route GET
    Json, Router,                                // Trả về JSON và gom các route vào Router
};
use image::{codecs::jpeg::JpegEncoder, DynamicImage}; // Nén ảnh RGBA -> RGB -> JPEG trực tiếp vào Vec<u8>
use serde::Serialize;                            // Cho phép chuyển struct StatsResponse sang JSON
use std::net::UdpSocket;                         // Lấy địa chỉ IP LAN của PC để in link cho điện thoại
use std::sync::{Arc, Mutex};                     // Chia sẻ `System` an toàn giữa các request bất đồng bộ
use sysinfo::System;                             // Đọc % CPU và dung lượng RAM
use xcap::Monitor;                               // Lấy màn hình chính và chụp khung hình

// --- 2. TRẠNG THÁI DÙNG CHUNG & DỮ LIỆU JSON ---
// Giữ `System` sống xuyên suốt để `refresh_cpu_usage()` tính đúng % CPU giữa 2 lần đo
#[derive(Clone)]
struct AppState {
    sys: Arc<Mutex<System>>,
}

// Dữ liệu JSON trả về tại endpoint GET /api/stats
#[derive(Serialize)]
struct StatsResponse {
    cpu_percent: f32,
    ram_used_gb: f64,
    ram_total_gb: f64,
    ram_percent: f64,
}

// --- 3. GIAO DIỆN WEB DASHBOARD (NHÚNG SẴN TRONG BINARY) ---

const DASHBOARD_HTML: &str = r#"<!DOCTYPE html>
<html lang="vi">
<head>
  <meta charset="UTF-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1.0" />
  <title>PC Remote Agent (RustPC)</title>
  <style>
    body { margin: 0; font-family: system-ui, sans-serif; background: #12141a; color: #e6e9ef; }
    header { padding: 12px 16px; background: #1c202a; display: flex; flex-wrap: wrap; gap: 16px; align-items: center; justify-content: space-between; border-bottom: 1px solid #2b3140; }
    .metrics { display: flex; gap: 16px; font-weight: 600; }
    .badge { background: #262c3a; padding: 6px 12px; border-radius: 8px; }
    .controls { display: flex; gap: 8px; align-items: center; }
    button { background: #00a8e8; color: #09131a; border: none; padding: 7px 14px; border-radius: 6px; font-weight: 700; cursor: pointer; }
    button.paused { background: #f59e0b; }
    main { padding: 12px; display: flex; justify-content: center; }
    #screen { max-width: 100%; max-height: 82vh; border: 2px solid #2b3140; border-radius: 8px; background: #000; }
  </style>
</head>
<body>
  <header>
    <div class="metrics">
      <div class="badge">CPU: <span id="cpu">--</span>%</div>
      <div class="badge">RAM: <span id="ram">--</span></div>
    </div>
    <div class="controls">
      <button id="toggleBtn" onclick="toggleLive()">Tam dung</button>
    </div>
  </header>
  <main>
    <img id="screen" src="/api/screen" alt="Live Screen" />
  </main>

  <script>
    let live = true;
    const img = document.getElementById('screen');
    const toggleBtn = document.getElementById('toggleBtn');

    function toggleLive() {
      live = !live;
      toggleBtn.textContent = live ? 'Tam dung' : 'Tiep tuc';
      toggleBtn.classList.toggle('paused', !live);
      if (live) refreshScreen();
    }

    // Chỉ tải khung hình mới sau khi khung hình cũ đã load xong -> tránh nghẽn mạng
    function refreshScreen() {
      if (!live) return;
      img.src = '/api/screen?t=' + Date.now();
    }
    img.onload = () => setTimeout(refreshScreen, 400);
    img.onerror = () => setTimeout(refreshScreen, 1000);

    // Cập nhật chỉ số CPU/RAM mỗi 1 giây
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

// --- 4. CÁC HÀM TIỆN ÍCH ---

// Lấy địa chỉ IP LAN của PC để hiển thị link mở trên điện thoại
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

// Chụp màn hình chính và nén JPEG chất lượng 65 ngay trên bộ nhớ RAM (không ghi ra ổ đĩa)
fn capture_screen_jpeg() -> Result<Vec<u8>, String> {
    let monitors = Monitor::all().map_err(|e| e.to_string())?;
    let target = monitors
        .iter()
        .find(|m| m.is_primary())
        .or_else(|| monitors.first())
        .ok_or_else(|| "Khong tim thay man hinh nao".to_string())?;

    let rgba = target.capture_image().map_err(|e| e.to_string())?;
    let rgb = DynamicImage::ImageRgba8(rgba).to_rgb8(); // JPEG cần hệ màu RGB (3 kênh)

    let mut jpeg_bytes = Vec::new();
    let mut encoder = JpegEncoder::new_with_quality(&mut jpeg_bytes, 65);
    encoder.encode_image(&rgb).map_err(|e| e.to_string())?;

    Ok(jpeg_bytes)
}

// --- 5. CÁC ROUTE HANDLER CỦA AXUM ---

// GET / -> Trả về trang Dashboard điều khiển
async fn index_handler() -> Html<&'static str> {
    Html(DASHBOARD_HTML)
}

// GET /api/stats -> Đọc CPU & RAM hiện tại và trả về JSON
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

// GET /api/screen -> Chụp màn hình trong luồng blocking riêng để không làm nghẽn Tokio
async fn screen_handler() -> impl IntoResponse {
    match tokio::task::spawn_blocking(capture_screen_jpeg).await {
        Ok(Ok(bytes)) => (
            [
                (header::CONTENT_TYPE, "image/jpeg"),
                (header::CACHE_CONTROL, "no-store"), // Không cho trình duyệt cache ảnh cũ
            ],
            bytes,
        )
            .into_response(),
        Ok(Err(e)) => (StatusCode::INTERNAL_SERVER_ERROR, format!("Loi chup man hinh: {e}")).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, format!("Loi luong: {e}")).into_response(),
    }
}

// --- 6. HÀM MAIN KHỞI CHẠY WEB AGENT ---

#[tokio::main]
async fn main() {
    let state = AppState {
        sys: Arc::new(Mutex::new(System::new_all())),
    };

    // Ghép các route vào Axum Router
    let app = Router::new()
        .route("/", get(index_handler))
        .route("/api/stats", get(stats_handler))
        .route("/api/screen", get(screen_handler))
        .with_state(state);

    let port = 8090;
    let bind_addr = format!("0.0.0.0:{port}");
    let local_ip = detect_local_ip();

    let listener = tokio::net::TcpListener::bind(&bind_addr)
        .await
        .expect("Khong mo duoc cong 8080");

    println!("[pc-remote-agent] Dang chay tai:");
    println!("  - Tren may nay:       http://127.0.0.1:{port}");
    println!("  - Tren dien thoai/LAN: http://{local_ip}:{port}");

    axum::serve(listener, app).await.unwrap();
}

// 4. Chạy và kiểm tra
// PowerShell


// cargo run
// Mở trình duyệt trên PC vào [http://127.0.0.1:8080](http://127.0.0.1:8080) — bạn sẽ thấy chỉ số CPU / RAM nhảy số mỗi giây và ảnh màn hình cập nhật liên tục.

// Mở trình duyệt trên điện thoại (cùng Wi-Fi) vào link http://<IP_LAN>:8080 in trên terminal để xem màn hình PC trực tiếp trên điện thoại. (Nếu Windows Firewall hỏi quyền truy cập mạng, chọn Allow cho Private networks).

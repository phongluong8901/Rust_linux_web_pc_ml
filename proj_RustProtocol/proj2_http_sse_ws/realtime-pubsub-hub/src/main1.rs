use axum::{
    extract::{Query, State}, // Trích xuất tham số URL (?user=...) và trạng thái dùng chung (AppState)
    response::{
        sse::{Event, KeepAlive, Sse}, // Các kiểu phản hồi chuẩn Server-Sent Events (text/event-stream)
        Html, IntoResponse, // Trả về trang HTML thử nghiệm và trait chuyển đổi sang HTTP Response
    },
    routing::{get, post}, // Đăng ký định tuyến cho phương thức GET và POST
    Json, Router, // Tự động parse/serialize JSON và bộ định tuyến chính của axum
};
use serde::{Deserialize, Serialize}; // Macro tự sinh code chuyển đổi struct <-> JSON
use std::{convert::Infallible, env, error::Error, sync::Arc}; // Kiểu lỗi bất khả thi, đọc biến/tham số và con trỏ đếm tham chiếu Arc
use tokio::sync::broadcast; // Kênh phát sóng 1-nhiều (1 Sender -> nhiều Receiver) không chặn người gửi
use tokio_stream::{
    wrappers::{errors::BroadcastStreamRecvError, BroadcastStream}, // Bọc Receiver thành Stream và bắt lỗi Lagged khi đọc chậm
    Stream, StreamExt, // Trait Stream và các phương thức biến đổi luồng như filter_map
};

const CHANNEL_CAPACITY: usize = 16; // Sức chứa hàng đợi vòng (ring buffer) của kênh broadcast: tối đa 16 tin chưa đọc

// Trạng thái dùng chung cho toàn bộ các handler trong axum
struct AppState {
    tx: broadcast::Sender<String>, // Đầu phát sự kiện trung tâm; mỗi client kết nối sẽ gọi tx.subscribe()
}

// Tham số query trên URL khi client đăng ký nghe SSE (vd: /sse?user=phong)
#[derive(Deserialize)]
struct SubParams {
    user: Option<String>, // Tên định danh tùy chọn của người nghe
}

// Dữ liệu JSON đầu vào khi gọi POST /publish
#[derive(Deserialize)]
struct PublishPayload {
    sender: String,  // Tên người gửi tin
    message: String, // Nội dung thông điệp cần phát tới tất cả client
}

// Dữ liệu JSON phản hồi sau khi phát tin thành công
#[derive(Serialize)]
struct PublishResponse {
    status: &'static str, // Trạng thái xử lý ("ok")
    receivers: usize,     // Số lượng client đang lắng nghe nhận được tin tại thời điểm phát
}

// Cấu trúc sự kiện chuẩn hóa được đẩy xuống luồng SSE
#[derive(Serialize)]
struct HubEvent {
    sender: String,  // Người gửi
    message: String, // Nội dung tin nhắn
}

// Trang HTML giao diện tối giản tích hợp sẵn EventSource để test SSE trực tiếp trên trình duyệt
async fn index_page() -> Html<&'static str> {
    Html(
        r#"<!DOCTYPE html>
<html lang="vi">
<head><meta charset="utf-8"><title>Realtime PubSub Hub (SSE)</title></head>
<body style="font-family: monospace; background: #111; color: #eee; padding: 20px;">
  <h2>Realtime PubSub Hub - SSE Stream</h2>
  <div>
    <input id="sender" value="BrowserUser" placeholder="Ten cua ban" />
    <input id="msg" placeholder="Nhap tin nhan..." size="40" />
    <button onclick="sendMsg()">Publish (POST)</button>
  </div>
  <pre id="log" style="background: #1e1e1e; padding: 12px; margin-top: 15px; height: 300px; overflow-y: auto;"></pre>
  <script>
    const log = document.getElementById('log');
    const es = new EventSource('/sse?user=BrowserUser'); // Mở kết nối HTTP giữ liên tục nhận luồng SSE
    es.addEventListener('message', e => { log.textContent += '[MSG] ' + e.data + '\n'; });
    es.addEventListener('warning', e => { log.textContent += '[WARN] ' + e.data + '\n'; });
    async function sendMsg() {
      const sender = document.getElementById('sender').value;
      const message = document.getElementById('msg').value;
      await fetch('/publish', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ sender, message })
      });
      document.getElementById('msg').value = '';
    }
  </script>
</body>
</html>"#,
    )
}

// Handler xử lý kết nối SSE 1 chiều (Server -> Client) tại GET /sse
async fn sse_handler(
    State(state): State<Arc<AppState>>, // Lấy AppState được tiêm từ Router
    Query(params): Query<SubParams>,    // Đọc tham số ?user=... trên URL
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let rx = state.tx.subscribe(); // Tạo 1 đầu nhận độc lập gắn vào kênh phát sóng chung
    let user = params.user.unwrap_or_else(|| "anon".to_string()); // Gán tên mặc định nếu không truyền ?user=
    println!("[SSE] Client '{user}' da ket noi (Tong nguoi nghe: {})", state.tx.receiver_count());

    // Chuyển broadcast::Receiver thành luồng Event của SSE
    let stream = BroadcastStream::new(rx).filter_map(move |res| match res {
        Ok(json_msg) => {
            // Đóng gói chuỗi JSON thành sự kiện SSE có tên event là "message"
            Some(Ok(Event::default().event("message").data(json_msg)))
        }
        Err(BroadcastStreamRecvError::Lagged(skipped)) => {
            // Khi client đọc quá chậm và hàng đợi 16 tin bị ghi đè, báo cảnh báo thay vì làm nghẽn người gửi
            let warn = format!("Client '{user}' doc cham, da bo lo {skipped} su kien!");
            Some(Ok(Event::default().event("warning").data(warn)))
        }
    });

    // Trả về phản hồi Content-Type: text/event-stream kèm ping giữ kết nối định kỳ
    Sse::new(stream).keep_alive(KeepAlive::default())
}

// Handler nhận tin nhắn qua HTTP POST /publish và phát ngay tới mọi client đang nghe
async fn publish_handler(
    State(state): State<Arc<AppState>>, // Lấy AppState chứa đầu phát tx
    Json(payload): Json<PublishPayload>, // Tự động giải mã JSON body thành struct PublishPayload
) -> impl IntoResponse {
    let event = HubEvent {
        sender: payload.sender,   // Gán tên người gửi
        message: payload.message, // Gán nội dung tin nhắn
    };
    let serialized = serde_json::to_string(&event).unwrap_or_default(); // Chuyển sự kiện thành chuỗi JSON

    // Gửi không chặn (non-blocking): trả về số lượng receiver nhận được (0 nếu chưa có ai nghe)
    let receivers = state.tx.send(serialized).unwrap_or(0);
    println!("[PUBLISH] Phat tin toi {receivers} client: {}", event.message);

    // Trả về JSON xác nhận kèm số người nhận hiện tại
    Json(PublishResponse {
        status: "ok",
        receivers,
    })
}

#[tokio::main] // Khởi chạy runtime bất đồng bộ tokio
async fn main() -> Result<(), Box<dyn Error>> {
    let addr = env::args() // Đọc địa chỉ cổng từ tham số dòng lệnh (mặc định 127.0.0.1:18082)
        .nth(1)
        .unwrap_or_else(|| "127.0.0.1:18082".to_string());

    let (tx, _rx) = broadcast::channel::<String>(CHANNEL_CAPACITY); // Khởi tạo kênh broadcast sức chứa 16 tin
    let state = Arc::new(AppState { tx }); // Bọc AppState trong Arc để chia sẻ an toàn giữa các request

    // Khai báo các route của ứng dụng web
    let app = Router::new()
        .route("/", get(index_page)) // Trang HTML test trực quan
        .route("/sse", get(sse_handler)) // Luồng nhận sự kiện 1 chiều Server-Sent Events
        .route("/publish", post(publish_handler)) // API đẩy sự kiện mới vào Hub
        .with_state(state); // Gắn AppState vào toàn bộ Router

    let listener = tokio::net::TcpListener::bind(&addr).await?; // Mở cổng TCP lắng nghe kết nối HTTP
    println!("[PUBSUB HUB] Dang chay tai http://{addr}");
    println!("  - Mo trinh duyet: http://{addr}/");
    println!("  - Nghe SSE CLI  : curl.exe -N http://{addr}/sse?user=cli");

    axum::serve(listener, app).await?; // Chạy máy chủ HTTP axum phục vụ các kết nối đến
    Ok(())
}

// 4. Chạy và kiểm tra
// Terminal 1 (Chạy PubSub Hub):
// cargo run
// Terminal 2 (Mở luồng lắng nghe SSE liên tục bằng curl.exe -N):
// curl.exe -N "http://127.0.0.1:18082/sse?user=cli-watcher"
// Terminal 3 (Bắn thử sự kiện bằng POST /publish hoặc mở trình duyệt vào [http://127.0.0.1:18082/](http://127.0.0.1:18082/)):
// curl.exe -X POST http://127.0.0.1:18082/publish -H "Content-Type: application/json" -d "{\"sender\":\"Phong\",\"message\":\"Xin chao SSE Hub!\"}"

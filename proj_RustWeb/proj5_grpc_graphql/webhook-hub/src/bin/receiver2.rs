use axum::{
    body::Bytes,
    extract::State, // [M] Đọc danh sách event_id đã xử lý từ State
    http::{HeaderMap, StatusCode},
    routing::post,
    Router,
};
use std::collections::HashSet; // [M] Lưu tập event_id đã xử lý (Idempotency)
use std::sync::{Arc, Mutex};
use webhook_hub::{now_unix_secs, verify_signature, MAX_SKEW_SECS, WEBHOOK_SECRET};

type SeenEvents = Arc<Mutex<HashSet<String>>>; // [M] Kiểu State chia sẻ an toàn giữa các request

async fn handle_webhook(
    State(seen): State<SeenEvents>, // [M] Tiêm State vào handler
    headers: HeaderMap,
    body: Bytes,
) -> (StatusCode, String) {
    // 1. Đọc và kiểm tra X-Timestamp (chống Replay Attack) [M]
    let ts: u64 = match headers
        .get("x-timestamp")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse().ok())
    {
        Some(t) => t,
        None => return (StatusCode::BAD_REQUEST, "Missing or invalid X-Timestamp".into()),
    };

    if now_unix_secs().abs_diff(ts) > MAX_SKEW_SECS { // [M] Từ chối gói tin cũ quá 60 giây
        println!("[Receiver] TU CHOI: Goi tin het han (ts={ts})!");
        return (StatusCode::UNAUTHORIZED, "Expired timestamp (Replay rejected)".into());
    }

    // 2. Xác thực chữ ký HMAC-SHA256 kèm timestamp
    let sig = headers
        .get("x-signature-256")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");

    if !verify_signature(WEBHOOK_SECRET, ts, &body, sig) {
        println!("[Receiver] TU CHOI: Chu ky khong hop le!");
        return (StatusCode::UNAUTHORIZED, "Invalid HMAC signature".into());
    }

    // 3. Parse JSON và kiểm tra Idempotency theo event_id [M]
    let payload: serde_json::Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(_) => return (StatusCode::BAD_REQUEST, "Invalid JSON".into()),
    };

    let event_id = match payload.get("event_id").and_then(|v| v.as_str()) {
        Some(id) => id.to_string(),
        None => return (StatusCode::BAD_REQUEST, "Missing event_id".into()),
    };

    let is_new = seen.lock().unwrap().insert(event_id.clone()); // [M] insert() trả false nếu event_id đã tồn tại
    if !is_new {
        println!("[Receiver] BO QUA: Su kien '{}' da xu ly truoc do (Idempotent).", event_id);
        return (StatusCode::OK, format!("Duplicate event '{}' ignored", event_id));
    }

    println!("[Receiver] HOP LE -> Xu ly su kien moi '{}': {}", event_id, payload);
    (StatusCode::OK, "Webhook accepted".into())
}

#[tokio::main]
async fn main() {
    let seen: SeenEvents = Arc::new(Mutex::new(HashSet::new())); // [M] Khởi tạo bộ nhớ lưu event_id

    let app = Router::new()
        .route("/webhook", post(handle_webhook))
        .with_state(seen); // [M] Gắn State vào Router

    let listener = tokio::net::TcpListener::bind("127.0.0.1:8097")
        .await
        .unwrap();
    println!("Webhook Receiver dang chay tai http://127.0.0.1:8097/webhook");
    axum::serve(listener, app).await.unwrap();
}
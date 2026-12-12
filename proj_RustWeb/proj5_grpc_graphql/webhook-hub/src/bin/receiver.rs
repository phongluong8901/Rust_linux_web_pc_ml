use axum::{
    body::Bytes,
    extract::State,
    http::{HeaderMap, StatusCode},
    routing::post,
    Router,
};
use std::collections::HashSet;
use std::sync::{
    atomic::{AtomicUsize, Ordering}, // [M] Bộ đếm nguyên tử để giả lập lỗi 500 ở 2 lần đầu
    Arc, Mutex,
};
use webhook_hub::{now_unix_secs, verify_signature, MAX_SKEW_SECS, WEBHOOK_SECRET};

struct ReceiverState { // [M] Gom HashSet idempotency và bộ đếm giả lập lỗi vào 1 struct
    seen: Mutex<HashSet<String>>,
    flaky_hits: AtomicUsize, // [M] Đếm số lần nhận gói "evt_flaky*"
}

type SharedState = Arc<ReceiverState>;

async fn handle_webhook(
    State(state): State<SharedState>,
    headers: HeaderMap,
    body: Bytes,
) -> (StatusCode, String) {
    // 1. Kiểm tra X-Timestamp
    let ts: u64 = match headers
        .get("x-timestamp")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse().ok())
    {
        Some(t) => t,
        None => return (StatusCode::BAD_REQUEST, "Missing or invalid X-Timestamp".into()),
    };

    if now_unix_secs().abs_diff(ts) > MAX_SKEW_SECS {
        println!("[Receiver] TU CHOI: Goi tin het han (ts={ts})!");
        return (StatusCode::UNAUTHORIZED, "Expired timestamp (Replay rejected)".into());
    }

    // 2. Xác thực chữ ký HMAC-SHA256
    let sig = headers
        .get("x-signature-256")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");

    if !verify_signature(WEBHOOK_SECRET, ts, &body, sig) {
        println!("[Receiver] TU CHOI: Chu ky khong hop le!");
        return (StatusCode::UNAUTHORIZED, "Invalid HMAC signature".into());
    }

    // 3. Parse JSON & lấy event_id
    let payload: serde_json::Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(_) => return (StatusCode::BAD_REQUEST, "Invalid JSON".into()),
    };

    let event_id = match payload.get("event_id").and_then(|v| v.as_str()) {
        Some(id) => id.to_string(),
        None => return (StatusCode::BAD_REQUEST, "Missing event_id".into()),
    };

    // 4. Giả lập lỗi 500 tạm thời ở 2 lần đầu cho sự kiện "evt_flaky*" [M]
    if event_id.starts_with("evt_flaky") {
        let attempt = state.flaky_hits.fetch_add(1, Ordering::SeqCst) + 1;
        if attempt <= 2 {
            println!("[Receiver] GIA LAP LOI 500 (lan thu {attempt}/2) cho '{}'", event_id);
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Temporary DB error (attempt {attempt})"),
            );
        }
    }

    // 5. Kiểm tra Idempotency (chỉ đánh dấu đã xử lý khi nghiệp vụ thành công)
    let is_new = state.seen.lock().unwrap().insert(event_id.clone());
    if !is_new {
        println!("[Receiver] BO QUA: Su kien '{}' da xu ly truoc do (Idempotent).", event_id);
        return (StatusCode::OK, format!("Duplicate event '{}' ignored", event_id));
    }

    println!("[Receiver] HOP LE -> Xu ly thanh cong '{}': {}", event_id, payload);
    (StatusCode::OK, "Webhook accepted".into())
}

#[tokio::main]
async fn main() {
    let state: SharedState = Arc::new(ReceiverState {
        seen: Mutex::new(HashSet::new()),
        flaky_hits: AtomicUsize::new(0),
    });

    let app = Router::new()
        .route("/webhook", post(handle_webhook))
        .with_state(state);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:8097")
        .await
        .unwrap();
    println!("Webhook Receiver dang chay tai http://127.0.0.1:8097/webhook");
    axum::serve(listener, app).await.unwrap();
}
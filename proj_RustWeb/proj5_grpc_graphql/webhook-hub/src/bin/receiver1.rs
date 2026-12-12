use axum::{
    body::Bytes, // Đọc raw body (không parse JSON trước vì cần giữ nguyên từng byte để kiểm tra HMAC)
    http::{HeaderMap, StatusCode},
    routing::post,
    Router,
};
use webhook_hub::{verify_signature, WEBHOOK_SECRET};

async fn handle_webhook(headers: HeaderMap, body: Bytes) -> (StatusCode, String) {
    // 1. Lấy chữ ký từ header X-Signature-256
    let sig = headers
        .get("x-signature-256")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");

    // 2. Xác thực chữ ký trên raw body
    if !verify_signature(WEBHOOK_SECRET, &body, sig) {
        println!("[Receiver] TU CHOI: Chu ky khong hop le!");
        return (StatusCode::UNAUTHORIZED, "Invalid HMAC signature".into());
    }

    // 3. Chữ ký hợp lệ -> mới parse JSON để xử lý nghiệp vụ
    let payload: serde_json::Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(_) => return (StatusCode::BAD_REQUEST, "Invalid JSON".into()),
    };

    println!("[Receiver] HOP LE -> Nhan su kien: {}", payload);
    (StatusCode::OK, "Webhook accepted".into())
}

#[tokio::main]
async fn main() {
    let app = Router::new().route("/webhook", post(handle_webhook));

    let listener = tokio::net::TcpListener::bind("127.0.0.1:8097")
        .await
        .unwrap();
    println!("Webhook Receiver dang chay tai http://127.0.0.1:8097/webhook");
    axum::serve(listener, app).await.unwrap();
}
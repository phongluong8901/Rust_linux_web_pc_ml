use serde_json::json;
use webhook_hub::{sign_payload, WEBHOOK_SECRET};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let client = reqwest::Client::new();
    let url = "http://127.0.0.1:8097/webhook";

    let body = json!({
        "event_id": "evt_001",
        "event": "node.alert",
        "node": "edge-esp32-03",
        "temp_c": 78.5
    })
    .to_string(); // Chuyển thành chuỗi byte cố định trước khi ký

    // 1. Gửi gói HỢP LỆ (ký đúng WEBHOOK_SECRET)
    let valid_sig = sign_payload(WEBHOOK_SECRET, body.as_bytes());
    let resp1 = client
        .post(url)
        .header("Content-Type", "application/json")
        .header("X-Signature-256", &valid_sig)
        .body(body.clone())
        .send()
        .await?;
    println!("[Sender] Goi hop le   -> {} | {}", resp1.status(), resp1.text().await?);

    // 2. Gửi gói GIẢ MẠO (kẻ tấn công sửa temp_c từ 78.5 thành 20.0 nhưng giữ nguyên chữ ký cũ)
    let tampered_body = body.replace("78.5", "20.0");
    let resp2 = client
        .post(url)
        .header("Content-Type", "application/json")
        .header("X-Signature-256", &valid_sig)
        .body(tampered_body)
        .send()
        .await?;
    println!("[Sender] Goi gia mao  -> {} | {}", resp2.status(), resp2.text().await?);

    Ok(())
}
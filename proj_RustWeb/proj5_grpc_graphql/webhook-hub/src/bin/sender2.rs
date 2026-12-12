use serde_json::json;
use webhook_hub::{now_unix_secs, sign_payload, WEBHOOK_SECRET};

async fn send_event( // [M] Hàm phụ gửi 1 gói Webhook kèm X-Timestamp và X-Signature-256
    client: &reqwest::Client,
    url: &str,
    ts: u64,
    body: String,
) -> Result<(reqwest::StatusCode, String), reqwest::Error> {
    let sig = sign_payload(WEBHOOK_SECRET, ts, body.as_bytes());
    let resp = client
        .post(url)
        .header("Content-Type", "application/json")
        .header("X-Timestamp", ts.to_string()) // [M] Gửi kèm timestamp trong header
        .header("X-Signature-256", sig)
        .body(body)
        .send()
        .await?;
    Ok((resp.status(), resp.text().await?))
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let client = reqwest::Client::new();
    let url = "http://127.0.0.1:8097/webhook";
    let now = now_unix_secs();

    let body1 = json!({
        "event_id": "evt_100",
        "event": "node.alert",
        "temp_c": 78.5
    })
    .to_string();

    // 1. Gửi gói HỢP LỆ lần đầu
    let (s1, t1) = send_event(&client, url, now, body1.clone()).await?;
    println!("[Sender] 1. Goi hop le     -> {} | {}", s1, t1);

    // 2. Gửi TRÙNG event_id "evt_100" -> Receiver trả 200 nhưng bỏ qua không xử lý lại [M]
    let (s2, t2) = send_event(&client, url, now, body1).await?;
    println!("[Sender] 2. Goi trung ID   -> {} | {}", s2, t2);

    // 3. Gửi gói QUÁ HẠN (cũ 120 giây, dù ký đúng secret) -> bị chặn 401 [M]
    let body_old = json!({
        "event_id": "evt_101",
        "event": "node.alert",
        "temp_c": 80.0
    })
    .to_string();
    let (s3, t3) = send_event(&client, url, now - 120, body_old).await?;
    println!("[Sender] 3. Goi qua han    -> {} | {}", s3, t3);

    Ok(())
}
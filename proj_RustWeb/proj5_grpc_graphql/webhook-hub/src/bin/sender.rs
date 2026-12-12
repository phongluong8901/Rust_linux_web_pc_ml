use serde_json::json;
use std::time::Duration; // [M] Dùng cho thời gian ngủ Exponential Backoff
use webhook_hub::{now_unix_secs, sign_payload, WEBHOOK_SECRET};

async fn send_with_retry( // [M] Gửi Webhook kèm tự động retry khi gặp lỗi 5xx hoặc lỗi mạng
    client: &reqwest::Client,
    url: &str,
    body: &str,
    max_attempts: u32,
) -> Result<String, String> {
    let mut delay_secs = 1_u64; // [M] Thời gian chờ ban đầu: 1 giây (sau đó 2s -> 4s)

    for attempt in 1..=max_attempts {
        let ts = now_unix_secs(); // [M] Luôn lấy timestamp mới và ký lại ở mỗi lần retry
        let sig = sign_payload(WEBHOOK_SECRET, ts, body.as_bytes());

        let result = client
            .post(url)
            .header("Content-Type", "application/json")
            .header("X-Timestamp", ts.to_string())
            .header("X-Signature-256", sig)
            .body(body.to_string())
            .send()
            .await;

        match result {
            Ok(resp) => {
                let status = resp.status();
                let text = resp.text().await.unwrap_or_default();

                if status.is_success() { // [M] 2xx -> Thành công, dừng vòng lặp ngay
                    return Ok(format!("[Lan {attempt}] {} | {}", status, text));
                }

                // [M] Chỉ retry với lỗi 5xx hoặc 429; lỗi 4xx (sai payload/chữ ký) dừng luôn
                if !status.is_server_error() && status != reqwest::StatusCode::TOO_MANY_REQUESTS {
                    return Err(format!("[Lan {attempt}] Khong retry loi client: {} | {}", status, text));
                }

                println!("[Sender] Lan {attempt}/{max_attempts} that bai ({} | {}).", status, text);
            }
            Err(e) => {
                println!("[Sender] Lan {attempt}/{max_attempts} loi mang: {}", e);
            }
        }

        if attempt < max_attempts { // [M] Nếu còn lượt thử thì ngủ theo cấp số nhân rồi thử lại
            println!("[Sender] Cho {}s (Exponential Backoff) truoc khi thu lai...", delay_secs);
            tokio::time::sleep(Duration::from_secs(delay_secs)).await;
            delay_secs *= 2; // [M] Nhân đôi thời gian chờ cho lần tiếp theo
        }
    }

    Err(format!("That bai sau {max_attempts} lan thu."))
}

#[tokio::main]
async fn main() {
    let client = reqwest::Client::new();
    let url = "http://127.0.0.1:8097/webhook";

    let body = json!({
        "event_id": "evt_flaky_01", // [M] Tiền tố "evt_flaky" khiến Receiver giả lập lỗi 500 ở 2 lần đầu
        "event": "payment.succeeded",
        "amount": 250000
    })
    .to_string();

    println!("[Sender] Bat dau gui su kien 'evt_flaky_01'...");
    match send_with_retry(&client, url, &body, 4).await {
        Ok(msg) => println!("[Sender] THANH CONG -> {}", msg),
        Err(err) => println!("[Sender] BO CUOC    -> {}", err),
    }
}
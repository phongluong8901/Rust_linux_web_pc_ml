use hmac::{Hmac, Mac}; // [M] Ký HMAC-SHA256 cho Webhook
use rumqttc::{AsyncClient, Event, Incoming, MqttOptions, QoS};
use serde_json::{json, Value}; // [M] Parse payload cảm biến & tạo JSON cảnh báo
use sha2::Sha256; // [M] Thuật toán SHA-256
use std::time::{Duration, SystemTime, UNIX_EPOCH}; // [M] Lấy Unix timestamp cho X-Timestamp

type HmacSha256 = Hmac<Sha256>;

const WEBHOOK_URL: &str = "http://127.0.0.1:8097/webhook"; // [M] Địa chỉ receiver của proj webhook-hub
const WEBHOOK_SECRET: &[u8] = b"super_secret_key_2026"; // [M] Khóa chung khớp với webhook-hub
const TEMP_THRESHOLD: f64 = 75.0; // [M] Ngưỡng nhiệt độ kích hoạt cảnh báo

fn now_unix_secs() -> u64 {
    // [M] Lấy timestamp hiện tại (giây)
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

fn sign_payload(secret: &[u8], timestamp: u64, body: &[u8]) -> String {
    // [M] Ký đúng chuẩn "{timestamp}.{body}"
    let mut mac = HmacSha256::new_from_slice(secret).expect("HMAC key hop le");
    mac.update(format!("{timestamp}.").as_bytes());
    mac.update(body);
    format!("sha256={}", hex::encode(mac.finalize().into_bytes()))
}

async fn send_webhook_alert(http: reqwest::Client, payload: Value) { // [M] Ký & gửi cảnh báo sang webhook-hub
    let body = payload.to_string();
    let ts = now_unix_secs();
    let sig = sign_payload(WEBHOOK_SECRET, ts, body.as_bytes());

    match http
        .post(WEBHOOK_URL)
        .header("Content-Type", "application/json")
        .header("X-Timestamp", ts.to_string())           // [M] Chống Replay Attack
        .header("X-Signature-256", sig)                  // [M] Xác thực chữ ký HMAC
        .body(body)
        .send()
        .await
    {
        Ok(resp) => {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            println!("[Bridge -> Webhook] {} | {}", status, text);
        }
        Err(e) => {
            println!("[Bridge -> Webhook] Loi ket noi (da bat webhook-hub receiver chua?): {}", e);
        }
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut opts = MqttOptions::new("rust-sub-phong-01", "broker.emqx.io", 1883);
    opts.set_keep_alive(Duration::from_secs(10));

    let (client, mut eventloop) = AsyncClient::new(opts, 10);
    let http = reqwest::Client::new(); // [M] Dùng chung 1 HTTP client cho các lần bắn Webhook
    let topic = "phong_iot_2026/+/+";

    client.subscribe(topic, QoS::AtLeastOnce).await?;
    println!("[Bridge] Dang nghe '{}' -> day canh bao sang {}", topic, WEBHOOK_URL);

    while let Ok(notification) = eventloop.poll().await {
        if let Event::Incoming(Incoming::Publish(p)) = notification {
            let payload_str = String::from_utf8_lossy(&p.payload).to_string();
            let device_id = p.topic.split('/').nth(1).unwrap_or("unknown").to_string(); // [M] Tách tên thiết bị từ topic

            if p.topic.ends_with("/status") {
                println!("[TRANG THAI] {} -> {}", p.topic, payload_str);

                if payload_str.trim() == "OFFLINE" { // [M] Thiết bị rớt mạng (LWT) -> bắn Webhook ngay
                    let alert = json!({
                        "event_id": format!("evt_offline_{}_{}", device_id, now_unix_secs()),
                        "event": "device.offline",
                        "device_id": device_id
                    });
                    tokio::spawn(send_webhook_alert(http.clone(), alert)); // [M] Chạy nền để không chặn vòng lặp MQTT
                }
            } else {
                println!("[TELEMETRY]  {} -> {}", p.topic, payload_str);

                // [M] Kiểm tra nếu nhiệt độ vượt ngưỡng 75°C -> bắn Webhook cảnh báo
                if let Ok(data) = serde_json::from_str::<Value>(&payload_str) {
                    let temp = data.get("temp_c").and_then(Value::as_f64).unwrap_or(0.0);
                    let seq = data.get("seq").and_then(Value::as_u64).unwrap_or(0);

                    if temp > TEMP_THRESHOLD {
                        let alert = json!({
                            "event_id": format!("evt_overheat_{}_{}_{}", device_id, seq, now_unix_secs()),
                            "event": "device.overheat",
                            "device_id": device_id,
                            "temp_c": temp
                        });
                        println!("[Bridge] CANH BAO: {} nong {}°C -> ban Webhook!", device_id, temp);
                        tokio::spawn(send_webhook_alert(http.clone(), alert));
                    }
                }
            }
        }
    }

    Ok(())
}
use rumqttc::{AsyncClient, MqttOptions, QoS};
use serde_json::json;
use std::time::Duration;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut opts = MqttOptions::new("rust-pub-esp32-01", "broker.emqx.io", 1883);
    opts.set_keep_alive(Duration::from_secs(10));

    let (client, mut eventloop) = AsyncClient::new(opts, 10);
    let topic = "phong_iot_2026/esp32_01/telemetry";

    // Bắt buộc chạy eventloop ở task nền để rumqttc thực sự đẩy gói tin ra card mạng
    tokio::spawn(async move {
        while eventloop.poll().await.is_ok() {}
    });

    // Giả lập ESP32 gửi 5 bản tin nhiệt độ tăng dần
    for i in 1..=5 {
        let temp = 60.0 + (i as f64) * 5.0; // 65.0 -> 70.0 -> 75.0 -> 80.0 -> 85.0
        let payload = json!({
            "device_id": "esp32_01",
            "seq": i,
            "temp_c": temp
        })
        .to_string();

        client
            .publish(topic, QoS::AtMostOnce, false, payload.as_bytes()) // false = không bật retain
            .await?;
        println!("[ESP32 Pub] Da gui #{}: {}", i, payload);
        tokio::time::sleep(Duration::from_secs(1)).await;
    }

    tokio::time::sleep(Duration::from_millis(500)).await; // Chờ nửa giây để gói cuối kịp bay ra mạng
    Ok(())
}
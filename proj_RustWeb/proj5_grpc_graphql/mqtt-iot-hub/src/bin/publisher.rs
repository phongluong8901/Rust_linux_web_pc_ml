use rumqttc::{AsyncClient, LastWill, MqttOptions, QoS}; // [M] Thêm LastWill để cài di chúc khi mất kết nối đột ngột
use serde_json::json;
use std::time::Duration;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let device_id = "esp32_01";
    let status_topic = format!("phong_iot_2026/{device_id}/status"); // [M] Kênh báo ONLINE / OFFLINE
    let telemetry_topic = format!("phong_iot_2026/{device_id}/telemetry");

    let mut opts = MqttOptions::new("rust-pub-esp32-01", "broker.emqx.io", 1883);
    opts.set_keep_alive(Duration::from_secs(5)); // [M] Giảm keep_alive xuống 5s để Broker phát hiện mất mạng nhanh hơn

    // [M] Cài Last Will: nếu ESP32 ngắt đột ngột (Ctrl+C / mất điện), Broker tự bắn "OFFLINE"
    opts.set_last_will(LastWill::new(
        &status_topic,
        "OFFLINE",
        QoS::AtLeastOnce,
        false,
    ));

    let (client, mut eventloop) = AsyncClient::new(opts, 10);

    tokio::spawn(async move {
        while eventloop.poll().await.is_ok() {}
    });

    // [M] Báo ONLINE ngay khi khởi động
    client
        .publish(&status_topic, QoS::AtLeastOnce, false, "ONLINE")
        .await?;
    println!("[ESP32 Pub] Da bao ONLINE. Bam Ctrl+C bat ky luc nao de gia lap mat dien!");

    // [M] Gửi nhiệt độ liên tục mỗi 2 giây bằng QoS 1
    for i in 1..=20 {
        let temp = 60.0 + ((i % 6) as f64) * 5.0; // Dao động 65.0 -> 85.0°C
        let payload = json!({
            "device_id": device_id,
            "seq": i,
            "temp_c": temp
        })
        .to_string();

        client
            .publish(&telemetry_topic, QoS::AtLeastOnce, false, payload.as_bytes()) // [M] Dùng QoS 1
            .await?;
        println!("[ESP32 Pub] Da gui #{}: {}", i, payload);
        tokio::time::sleep(Duration::from_secs(2)).await;
    }

    Ok(())
}
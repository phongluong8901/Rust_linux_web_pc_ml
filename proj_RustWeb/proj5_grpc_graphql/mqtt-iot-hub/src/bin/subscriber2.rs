use rumqttc::{AsyncClient, Event, Incoming, MqttOptions, QoS};
use std::time::Duration;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut opts = MqttOptions::new("rust-sub-phong-01", "broker.emqx.io", 1883);
    opts.set_keep_alive(Duration::from_secs(10));

    let (client, mut eventloop) = AsyncClient::new(opts, 10);
    let topic = "phong_iot_2026/+/+"; // [M] Wildcard '+': nghe mọi device_id và mọi loại kênh (telemetry, status)

    client.subscribe(topic, QoS::AtLeastOnce).await?; // [M] Nâng lên QoS 1 để đảm bảo nhận đủ gói tin
    println!("[Subscriber] Dang lang nghe wildcard '{}' (QoS 1)...", topic);

    while let Ok(notification) = eventloop.poll().await {
        if let Event::Incoming(Incoming::Publish(p)) = notification {
            let payload = String::from_utf8_lossy(&p.payload);

            if p.topic.ends_with("/status") { // [M] Phân loại riêng sự kiện ONLINE / OFFLINE (LWT)
                println!("[TRANG THAI] {} -> {}", p.topic, payload);
            } else {
                println!("[TELEMETRY]  {} -> {}", p.topic, payload);
            }
        }
    }

    Ok(())
}
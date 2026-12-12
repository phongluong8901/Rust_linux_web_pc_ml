use rumqttc::{AsyncClient, Event, Incoming, MqttOptions, QoS};
use std::time::Duration;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Kết nối tới MQTT Broker công khai (Client ID nên đặt riêng để không bị đá kết nối)
    let mut opts = MqttOptions::new("rust-sub-phong-01", "broker.emqx.io", 1883);
    opts.set_keep_alive(Duration::from_secs(10)); // Giữ kết nối sống bằng gói PING mỗi 10s

    let (client, mut eventloop) = AsyncClient::new(opts, 10); // Tạo cặp client gửi lệnh & vòng lặp mạng
    let topic = "phong_iot_2026/esp32_01/telemetry";

    client.subscribe(topic, QoS::AtMostOnce).await?; // Đăng ký nghe topic với QoS 0 (nhanh, nhẹ)
    println!("[Subscriber] Dang lang nghe topic '{}'...", topic);

    // Liên tục poll eventloop để nhận gói tin mạng từ Broker đẩy về
    while let Ok(notification) = eventloop.poll().await {
        if let Event::Incoming(Incoming::Publish(p)) = notification { // Chỉ bắt sự kiện có gói Publish mới
            let payload = String::from_utf8_lossy(&p.payload); // Chuyển byte nhận được sang chuỗi UTF-8
            println!("[Subscriber] Topic: {} | Payload: {}", p.topic, payload);
        }
    }

    Ok(())
}
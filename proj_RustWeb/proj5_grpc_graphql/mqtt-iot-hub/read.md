Tuy nhiên, trong hệ thống IoT thực tế, MQTT và Webhook lại nối trực tiếp với nhau theo mô hình Bridge:

Tầng thiết bị (ESP32 / Edge): Gửi dữ liệu cảm biến liên tục qua MQTT (gói tin siêu nhẹ, tối ưu cho mạng yếu và tiết kiệm pin).

Tầng cầu nối (Rust MQTT Subscriber): Lắng nghe topic MQTT; khi thấy bất thường (ví dụ temp_c > 75), nó tự động đóng gói sự kiện và bắn Webhook (kèm HMAC + Retry) sang server nghiệp vụ.

Nếu làm mqtt-iot-hub theo 3 bước, ta có thể đi theo hướng kết hợp luôn:

Bước 1: Dựng MQTT Publisher (giả lập ESP32) & MQTT Subscriber bằng rumqttc (dùng Broker công khai broker.emqx.io hoặc Mosquitto local để chạy ngay không cần cài phức tạp).

Bước 2: Dùng Wildcard Topic (iot/+/telemetry), QoS 1 và Last Will & Testament (LWT) để tự phát hiện khi thiết bị mất điện/rớt mạng đột ngột.

Bước 3: Nối thẳng MQTT Subscriber → webhook-hub (cổng 8097) bạn vừa viết — hễ cảm biến vượt ngưỡng là tự ký HMAC và bắn cảnh báo sang receiver.rs.

# ---

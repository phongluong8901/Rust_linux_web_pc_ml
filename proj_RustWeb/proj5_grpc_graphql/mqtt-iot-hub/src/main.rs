// 5. Chạy và kiểm tra
// Mở 2 cửa sổ PowerShell tại thư mục mqtt-iot-hub:

// Cửa sổ 1 (chạy trước để nghe):

// PowerShell

// cargo run --bin subscriber
// Cửa sổ 2 (giả lập ESP32 bắn dữ liệu):

// PowerShell

// cargo run --bin publisher
// Cửa sổ Subscriber sẽ nhận lần lượt 5 bản tin temp_c từ 65.0 đến 85.0 qua MQTT Broker. Chạy lên xanh báo mình để sang Bước 2: Wildcard Topic (+), QoS 1 và Last Will (LWT) phát hiện thiết bị rớt mạng nhé!

// ---
// Sang Bước 2: Wildcard Topic (+), QoS 1 và Last Will & Testament (LWT).

// Trong hệ thống IoT thực tế có nhiều thiết bị (ESP32, STM32, Luckfox...), ta cần 3 cơ chế cốt lõi của MQTT:

// Wildcard Topic (phong_iot_2026/+/+): Subscriber chỉ cần đăng ký 1 lần để nghe mọi thiết bị (+ khớp 1 cấp bất kỳ) và mọi loại kênh (telemetry, status).

// QoS 1 (AtLeastOnce): Đảm bảo gói tin không bị mất giữa đường (Broker bắt buộc gửi PUBACK xác nhận).

// Last Will & Testament (LWT): Thiết bị gửi trước "di chúc" (OFFLINE) cho Broker lúc mới kết nối. Nếu thiết bị mất điện hoặc rớt mạng đột ngột (không gọi disconnect()), Broker sẽ tự động phát tin OFFLINE thay cho nó.

// 3. Chạy và kiểm tra Last Will (LWT)
// Tắt subscriber cũ (Ctrl + C) rồi chạy lại trên 2 cửa sổ PowerShell:

// Cửa sổ 1: cargo run --bin subscriber

// Cửa sổ 2: cargo run --bin publisher

// Ngay khi bật publisher, cửa sổ subscriber sẽ in [TRANG THAI] phong_iot_2026/esp32_01/status -> ONLINE rồi nhận đều các gói [TELEMETRY].

// Để publisher chạy 2–3 nhịp rồi bấm Ctrl + C ở cửa sổ 2 (giả lập rút nguồn ESP32).

// Chờ khoảng 5–8 giây trên cửa sổ 1: Broker sẽ tự động bắn [TRANG THAI] phong_iot_2026/esp32_01/status -> OFFLINE dù publisher đã tắt hẳn.

// Chạy lên xanh báo mình để sang Bước 3 (bước cuối): Nối MQTT Subscriber → Webhook HMAC (webhook-hub cổng 8097) — hễ nhiệt độ > 75°C hoặc thiết bị OFFLINE là tự ký X-Signature-256 + X-Timestamp và bắn cảnh báo sang receiver.rs nhé!

// ---
// Sang Bước 3 (bước cuối của mqtt-iot-hub): Cầu nối MQTT → Webhook HMAC (webhook-hub cổng 8097).

// Lúc này subscriber.rs đóng vai trò là IoT Bridge:

// Nhận gói tin MQTT từ thiết bị qua broker.emqx.io.

// Hễ phát hiện nhiệt độ vượt ngưỡng (> 75°C) hoặc thiết bị OFFLINE (Last Will), nó tự đóng gói JSON (kèm event_id), ký HMAC-SHA256 đúng chuẩn {timestamp}.{body} bằng khóa super_secret_key_2026, rồi bắn thẳng sang receiver.rs của webhook-hub.

// 3. Chạy kiểm tra liên hoàn 3 cửa sổ PowerShell
// Cửa sổ 1 (chạy webhook-hub receiver trước):

// PowerShell

// cd D:\A_Self_Proj\learn_os\proj_RustWeb\proj5_grpc_graphql\webhook-hub
// cargo run --bin receiver
// Cửa sổ 2 (chạy mqtt-iot-hub bridge):

// PowerShell

// cd D:\A_Self_Proj\learn_os\proj_RustWeb\proj5_grpc_graphql\mqtt-iot-hub
// cargo run --bin subscriber
// Cửa sổ 3 (giả lập ESP32):

// PowerShell

// cd D:\A_Self_Proj\learn_os\proj_RustWeb\proj5_grpc_graphql\mqtt-iot-hub
// cargo run --bin publisher
// Quan sát kết quả liên hoàn:

// Nhiệt độ 65°C, 70°C, 75°C: Bridge chỉ in [TELEMETRY], không làm phiền Webhook.

// Nhiệt độ nhảy lên 80°C, 85°C: Bridge tự ký HMAC và bắn sang cửa sổ 1 → receiver.rs xác thực HOP LE -> Xu ly thanh cong 'evt_overheat_esp32_01_...'.

// Bấm Ctrl + C ở cửa sổ 3: sau vài giây Broker bắn OFFLINE → Bridge lập tức đẩy tiếp sự kiện device.offline sang cửa sổ 1.

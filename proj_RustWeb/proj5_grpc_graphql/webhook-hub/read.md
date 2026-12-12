Chiến luôn Project 11 (Nhóm 5): webhook-hub (Webhooks + Chữ ký HMAC-SHA256).

(Chọn Webhooks trước vì chạy 100% local không cần cài MQTT Broker ngoài; làm xong muốn thêm luôn MQTT cho ESP32 thì mình nối tiếp ngay sau.)

Webhooks là cơ chế đẩy sự kiện ngược từ Server A sang Server B qua HTTP POST (rất hay dùng cho thanh toán, GitHub, cảnh báo hệ thống). Điểm cốt lõi của Webhook là bảo mật bằng chữ ký HMAC-SHA256:

Sender dùng SECRET chung băm toàn bộ raw body thành chữ ký gửi trong header X-Signature-256.

Receiver tự băm lại raw body nhận được rồi so sánh bằng thuật toán constant-time (verify_slice) để chống giả mạo và chống sửa dữ liệu giữa đường.

Lộ trình 3 bước:

Bước 1: Viết hàm ký/xác thực HMAC-SHA256 dùng chung (src/lib.rs), dựng Receiver (receiver.rs) và Sender (sender.rs) test cả gói hợp lệ lẫn gói bị giả mạo.

Bước 2: Chống Replay Attack (kèm X-Timestamp vào chữ ký, từ chối gói cũ quá 60s) và Idempotency (chống xử lý trùng sự kiện theo event_id).

Bước 3: Thêm Retry tự động (Exponential Backoff) phía Sender khi Receiver tạm lỗi 500.
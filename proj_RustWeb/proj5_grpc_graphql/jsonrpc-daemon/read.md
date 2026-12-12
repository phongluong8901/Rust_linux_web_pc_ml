Được luôn. Để khép lại Nhóm 5 (Các giao thức API/RPC hiện đại) một cách trọn vẹn bên cạnh gRPC (nhị phân) và GraphQL (truy vấn linh hoạt), mình thêm Project 10: jsonrpc-daemon (JSON-RPC 2.0).

JSON-RPC 2.0 cực kỳ phổ biến trong các daemon điều khiển hệ thống/robot, LSP (VS Code), và node mạng vì nhẹ, dễ debug bằng mắt thường hơn gRPC, mà vẫn gọi hàm từ xa theo kiểu method + params rất gọn trên 1 endpoint duy nhất (/rpc).

(Nếu bạn thích làm MQTT cho IoT/ESP32 hoặc Webhooks + chữ ký HMAC hơn thì báo mình đổi, còn không thì chiến luôn jsonrpc-daemon theo 3 bước.)

Lộ trình 3 bước:

Bước 1: Dựng JSON-RPC 2.0 Server (axum + serde_json) xử lý các lệnh ping, sys.status, math.add và trả mã lỗi chuẩn (-32601, -32602).

Bước 2: Hỗ trợ Batch Request (gửi 1 mảng nhiều lệnh trong cùng 1 request) và Notification (gửi lệnh không cần trả lời khi bỏ qua id).

Bước 3: Chạy JSON-RPC over WebSocket để gọi lệnh 2 chiều và nhận thông báo đẩy từ daemon.
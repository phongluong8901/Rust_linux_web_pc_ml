- Nhóm 2: Realtime Web (WebSocket & SSE)
Điểm mạnh nhất của Rust Web là giữ hàng nghìn kết nối mở dài hạn mà tốn rất ít RAM (chỉ vài chục MB).

Gợi ý 3 — ws-control-hub (Trung tâm điều khiển & Stream Log Realtime): Server axum quản lý nhiều máy trạm/worker kết nối qua WebSocket: nhận heartbeat, chia phòng (room/channel), gửi lệnh điều khiển từ xa và đẩy log/trạng thái về giao diện Web qua SSE (Server-Sent Events) hoặc WebSocket.

Gợi ý 4 — ai-stream-proxy (Streaming Proxy cho LLM/SSE): Nhận luồng token dạng text/event-stream từ API bên ngoài, đệm/lọc dữ liệu, lưu log hội thoại vào SQLite bất đồng bộ và đẩy thẳng (stream) về trình duyệt không bị nghẽn.

# ---
cargo new ws-control-hub
cd ws-control-hub

- 
cargo new ws-worker-agent
cd ws-worker-agent
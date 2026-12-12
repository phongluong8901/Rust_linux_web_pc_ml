Lộ trình 4 bước gọn nhẹ:

Bước 1: Dựng khung Axum WebSocket cơ bản (/ws), nhận và phản hồi tin nhắn (Echo) để nắm luồng nâng cấp kết nối HTTP ➔ WS.

Bước 2: Tạo HubState lưu danh sách các Worker đang kết nối (worker_id + kênh gửi lệnh riêng mpsc::Sender).

Bước 3: Thêm API POST /workers/{id}/command để gửi lệnh từ bên ngoài xuống đúng Worker qua WebSocket.

Bước 4: Dùng tokio::sync::broadcast kết hợp SSE (GET /events) để đẩy log/heartbeat từ Worker lên trình duyệt theo thời gian thực.

# ---
Gọi là "đăng ký cùng lắng nghe" vì lệnh này mở một kết nối HTTP không bao giờ tự đóng, đồng thời cắm một đầu nhận riêng vào kênh phát sóng (broadcast) của server để hứng dữ liệu đẩy xuống theo thời gian thực.

Toàn bộ cơ chế chạy qua 3 tầng từ lúc bạn bấm Enter:

1. Tầng Rust Server: Đăng ký đầu nhận (subscribe)
Khi curl.exe gửi request GET /events tới Axum, hàm sse_events chạy và thực hiện đúng 2 việc:

let rx = state.events_tx.subscribe();: Tạo ra một Receiver (rx) độc lập dành riêng cho kết nối HTTP này và gắn vào bộ đệm vòng (ring buffer) của events_tx.

Nếu bạn mở 3 cửa sổ terminal cùng chạy curl.exe -N [http://127.0.0.1:3000/events](http://127.0.0.1:3000/events), server sẽ tạo ra 3 rx riêng biệt. Mỗi khi có Worker kết nối hoặc gửi log (events_tx.send(...)), Tokio sẽ phát bản sao tin nhắn đó tới tất cả các rx đang đăng ký.

2. Tầng Giao thức HTTP: Giữ ống TCP mở để "Lắng nghe"
HTTP thông thường: Server gửi header Content-Length: 120, client đọc đủ 120 byte là hiểu đã xong và đóng kết nối.

HTTP SSE (Sse::new(stream)): Axum trả về header Content-Type: text/event-stream kèm Transfer-Encoding: chunked (không báo trước tổng dung lượng).

Vì BroadcastStream là một luồng vô tận, handler sse_events không bao giờ trả về kết thúc. Socket TCP giữa curl và Rust được giữ sống liên tục:

Mỗi khi rx nhận được chuỗi mới từ events_tx, Axum bọc nó theo chuẩn SSE (data: [CONNECT] Worker...\n\n) và đẩy ngay xuống socket TCP.

KeepAlive định kỳ gửi ngầm một dòng comment rỗng (:\n\n) để hệ điều hành hoặc proxy không tưởng nhầm kết nối bị treo mà tự ngắt.

3. Tầng Client (curl.exe -N): Tắt bộ đệm để in tức thì
Mặc định, curl dùng bộ đệm (buffer) khoảng 16 KB — nó sẽ gom dữ liệu từ mạng cho đầy 16 KB rồi mới in ra màn hình một thể. Nếu thiếu cờ -N, server gửi vài chục byte log nhưng cửa sổ terminal của bạn sẽ im lìm không hiện gì.

Cờ -N (--no-buffer) ép curl tắt hoàn toàn bộ đệm: hễ socket TCP nhận được byte nào là in thẳng ra màn hình ngay lập tức, sau đó tiếp tục treo tại đó chờ gói tiếp theo cho đến khi bạn bấm Ctrl + C.
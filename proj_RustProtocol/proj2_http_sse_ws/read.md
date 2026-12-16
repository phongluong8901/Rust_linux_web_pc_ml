- Nhóm 2: Web & Giao thức Thời gian thực (HTTP/1.1 → HTTP/3, WS, SSE)
Hiểu sâu bản chất giao thức web thay vì chỉ gọi framework.
http1-from-scratch (tokio): Tự viết HTTP/1.1 Server từ TcpListener thuần: parse Request Line/Headers, hỗ trợ Keep-Alive, Chunked Transfer Encoding và phục vụ file tĩnh.
realtime-pubsub-hub (axum / tokio-tungstenite): Kết hợp WebSocket (2 chiều) và SSE — Server-Sent Events (1 chiều đẩy sự kiện), quản lý room, broadcast không chặn (non-blocking) và xử lý backpressure khi client đọc chậm.
http3-webtransport-lab (quinn + h3 + h3-quinn): Dựng server HTTP/3 thuần Rust, đo benchmark độ trễ so với HTTP/1.1 & HTTP/2 và thử nghiệm luồng WebTransport.

# ---
cargo new http1-from-scratch
cd http1-from-scratch

- 
cargo new realtime-pubsub-hub
cd realtime-pubsub-hub

- 
cargo new http3-webtransport-lab
cd http3-webtransport-lab
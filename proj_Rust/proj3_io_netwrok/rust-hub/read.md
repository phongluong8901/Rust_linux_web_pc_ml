Bắt đầu Project 1: rust-hub — Reverse WebSocket Control Server & Agent (HTTP/1.1 & WebSocket from Scratch).

Không dùng bất kỳ framework web nào (axum, actix, tungstenite), ta sẽ tự xây toàn bộ từ raw TcpStream qua 4 bước:

Bước 1: Raw HTTP/1.1 Server (tokio::net::TcpListener + bytes::BytesMut) — tự đọc luồng byte, tách header theo \r\n\r\n, kiểm tra X-API-Key và trả response chuẩn.

Bước 2: WebSocket Handshake (101 Switching Protocols bằng SHA-1 + Base64) & tự viết bộ mã hóa/giải mã WebSocket Frame (RFC 6455: FIN, Opcode, Masking, Payload Length).

Bước 3: Master Hub quản lý nhiều Worker kết nối ngược (Reverse WebSocket), xử lý Ping/Pong Heartbeat và bảng điều khiển CLI gửi lệnh exec_task xuống từng Worker.

Bước 4: Viết Worker Agent (tự kết nối ngược, tự reconnect khi rớt mạng, thực thi lệnh và stream task_output về Master).
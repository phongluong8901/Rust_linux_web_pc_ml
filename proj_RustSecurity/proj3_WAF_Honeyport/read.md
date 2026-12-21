- Nhóm 3: An ninh Mạng Chủ động, WAF & Honeypot (Network Security & Defense)
Kiểm kê bề mặt tấn công trong lab nội bộ và xây dựng lớp phòng thủ/giám sát ngay ở tầng ứng dụng.
async-service-auditor (tokio + socket2 + rustls): Trình kiểm kê cổng TCP bất đồng bộ có giới hạn tốc độ (Semaphore + timeout) dành cho mạng lab/thiết bị tự quản, đọc banner dịch vụ và kiểm tra thông tin chứng chỉ/phiên bản TLS trả về.
mini-waf-ratelimiter (axum + tower + regex + dashmap): Reverse proxy tường lửa ứng dụng web (WAF) kiểm tra/chặn mẫu payload đáng ngờ (SQLi, XSS, Path Traversal), giới hạn tần suất kiểu Token Bucket theo IP/endpoint và ghi log JSON có cấu trúc.
low-interaction-honeypot (tokio + serde_json + chrono): Bẫy tương tác thấp giả lập dịch vụ SSH/Telnet/HTTP (chỉ mô phỏng banner và hộp thoại đăng nhập, tuyệt đối không thực thi lệnh thật) để thu thập IP thăm dò, từ điển dò mật khẩu và payload quét tự động.

# ---
cargo new async-service-auditor
cd async-service-auditor

- 
cargo new low-interaction-honeypot
cd low-interaction-honeypot
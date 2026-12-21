Sang Project 3 (project cuối cùng của Nhóm 3 — An ninh Mạng Chủ động, WAF & Honeypot): low-interaction-honeypot (tokio + serde_json + chrono) — dựng bẫy tương tác thấp lắng nghe đồng thời 3 dịch vụ giả lập (SSH, Telnet, HTTP), chỉ mô phỏng banner và hộp thoại đăng nhập (tuyệt đối không thực thi lệnh thật), ghi toàn bộ IP thăm dò, cặp username/password brute-force và payload quét tự động ra tệp honeypot_events.jsonl.

Lộ trình 2 bước cho low-interaction-honeypot:

Bước 1: Dựng máy chủ bất đồng bộ mở song song 3 cổng bẫy (SSH 12222, Telnet 12323, HTTP 18081), xử lý giới hạn timeout/độ dài dữ liệu để chống treo kết nối và ghi log JSON Lines có dấu thời gian RFC3339 (chrono).
Bước 2: Bổ sung chế độ Tarpit (cố tình làm chậm phản hồi để kìm chân bot quét) và lệnh report phân tích honeypot_events.jsonl xuất thống kê Top IP tấn công, Top tài khoản/mật khẩu bị dò và các đường dẫn HTTP bị quét nhiều nhất.
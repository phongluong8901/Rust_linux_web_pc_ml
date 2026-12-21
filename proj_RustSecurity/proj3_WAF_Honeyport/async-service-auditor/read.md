Bắt đầu Nhóm 3 (An ninh Mạng Chủ động, WAF & Honeypot) với Project 1: async-service-auditor (tokio + socket2 + rustls) — trình kiểm kê cổng TCP bất đồng bộ có giới hạn tốc độ (Semaphore + timeout) dành cho mạng lab/thiết bị tự quản, tự động đọc banner dịch vụ (SSH, FTP, SMTP, HTTP) và bắt tay TLS để kiểm tra phiên bản giao thức, bộ mã hóa (cipher suite) cùng thông tin chứng chỉ X.509.

Lộ trình 2 bước cho async-service-auditor:

Bước 1: Dựng bộ quét TCP bất đồng bộ giới hạn đồng thời bằng Semaphore, cấu hình socket tầng thấp bằng socket2, tự động lấy banner dịch vụ (thụ động + HTTP HEAD) và kiểm toán TLS (tokio-rustls + x509-parser, hỗ trợ đọc cả chứng chỉ tự ký trong lab).
Bước 2: Bổ sung chế độ xuất báo cáo kiểm kê JSON (--json), cảnh báo nhanh các cấu hình yếu (chứng chỉ sắp/đã hết hạn, TLS cũ, cổng quản trị mở trần không mã hóa) và quét dải CIDR nhỏ trong mạng nội bộ.
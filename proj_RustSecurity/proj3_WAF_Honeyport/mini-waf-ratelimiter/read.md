Sang Project 2 của Nhóm 3 (An ninh Mạng Chủ động, WAF & Honeypot): mini-waf-ratelimiter (axum + regex + dashmap + serde_json) — dựng Reverse Proxy tường lửa ứng dụng web (WAF) kết hợp Token Bucket Rate Limiter ngay tại tầng middleware của axum:

Chặn tấn công tầng ứng dụng (WAF Regex): Giải mã percent-encoding (%27, %3C, %2e%2e) trước khi quét URI, Query String và Header để chặn SQLi, XSS, Path Traversal và Command Injection (403 Forbidden).
Giới hạn tần suất Token Bucket (DashMap): Cấp phát và nạp lại token theo thời gian thực cho từng cặp (IP, endpoint), tự động chặn bằng 429 Too Many Requests khi vượt ngưỡng burst.
Ghi log JSON có cấu trúc (waf_events.jsonl): Xuất đầy đủ timestamp, IP, phương thức, đường dẫn, hành động (ALLOW / BLOCK_WAF / RATE_LIMIT) và tên luật khớp.

Lộ trình 2 bước cho mini-waf-ratelimiter:

Bước 1: Dựng WAF Reverse Proxy (127.0.0.1:18088) + Backend nội bộ (127.0.0.1:18089) kèm middleware kiểm tra WAF (URI/Query/Headers), Token Bucket Rate Limiter theo IP và log JSON waf_events.jsonl.
Bước 2: Bổ sung quét HTTP Request Body (POST/PUT JSON & Form), IP Auto-Ban tạm thời (tự động khóa IP 60 giây nếu vi phạm WAF $\ge 3$ lần) và endpoint /_waf/stats xem thống kê thời gian thực.
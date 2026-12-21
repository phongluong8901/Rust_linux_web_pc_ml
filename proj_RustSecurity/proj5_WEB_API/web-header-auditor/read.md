Sang Project 2 của Nhóm 5 (Web/API AppSec): web-header-auditor (reqwest + url + serde_json) — trình quét thụ động đánh giá chính sách bảo mật HTTP của ứng dụng web:

Security Headers: Kiểm tra Strict-Transport-Security (HSTS), Content-Security-Policy (CSP — cảnh báo unsafe-inline / unsafe-eval), X-Content-Type-Options: nosniff, X-Frame-Options, Referrer-Policy.
Cookie Flags: Phân tích từng header Set-Cookie để phát hiện thiếu HttpOnly, Secure hoặc SameSite.
CORS & Information Disclosure: Cảnh báo cấu hình CORS quá mở (Access-Control-Allow-Origin: * kết hợp Access-Control-Allow-Credentials: true) và lộ phiên bản qua Server / X-Powered-By.
Chấm điểm (A–F): Tự động tính điểm bảo mật tổng quan theo mức độ nghiêm trọng của từng phát hiện.

Lộ trình 2 bước cho web-header-auditor:

Bước 1: Dựng lõi quét HTTP Headers, Cookie Flags, CORS, Banner Disclosure và tính điểm bảo mật (A–F).
Bước 2: Bổ sung phân tích HTML thụ động bằng scraper (kiểm tra <meta> CSP, <script> bên ngoài thiếu SRI integrity, <form> gửi dữ liệu không an toàn) và xuất báo cáo JSON (--json) / Markdown (--md).
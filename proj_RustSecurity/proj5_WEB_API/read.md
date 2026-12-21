- Nhóm 5: An ninh Ứng dụng Web & API (Web/API AppSec)
Hiểu rõ lỗ hổng web từ góc nhìn công cụ kiểm toán tự động trên ứng dụng lab nội bộ.
jwt-auth-auditor (jsonwebtoken + base64 + hmac + reqwest): Công cụ rà soát cấu hình JWT trên API test (phát hiện alg: none, thiếu exp/iss/aud, nhầm lẫn HMAC/RSA và kiểm tra độ yếu secret key bằng wordlist cục bộ).
web-header-auditor (reqwest + url + scraper + serde_json): Trình quét thụ động đánh giá chính sách bảo mật HTTP (CSP, HSTS, X-Content-Type-Options, cờ cookie HttpOnly/Secure/SameSite, cấu hình CORS quá mở, lộ banner server) và xuất báo cáo JSON/Markdown.
mini-dast-crawler (reqwest + tokio + scraper + url): Crawler bất đồng bộ lập bản đồ route/form cho app lab (như OWASP Juice Shop hoặc DVWA), kiểm tra an toàn dấu hiệu Reflected XSS, Open Redirect và lỗi truy cập chéo tham số (IDOR cơ bản).

# ---
cargo new jwt-auth-auditor
cd jwt-auth-auditor

- 
cargo new web-header-auditor
cd web-header-auditor

- 

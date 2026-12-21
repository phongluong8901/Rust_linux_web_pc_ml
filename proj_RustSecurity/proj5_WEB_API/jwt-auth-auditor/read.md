Bắt đầu Nhóm 5 (An ninh Ứng dụng Web & API — Web/API AppSec) với Project 1: jwt-auth-auditor (jsonwebtoken + base64 + hmac + serde_json) — công cụ kiểm toán cấu hình và nội dung JWT theo chuẩn phòng thủ AppSec:

Kiểm toán Header: Phát hiện alg: "none" (kể cả biến thể chữ hoa/thường), thuật toán yếu, hoặc tham số kid (Key ID) chứa ký tự nghi ngờ path traversal (../).
Kiểm toán Claims (Payload): Cảnh báo thiếu các trường bắt buộc (exp, iss, aud, sub, iat), token sống quá lâu (exp - iat > 24h), hoặc lỡ nhúng dữ liệu nhạy cảm dạng plaintext (password, secret, api_key, token).
Kiểm toán Cấu hình Secret: Đánh giá độ mạnh của secret key dùng để ký HMAC (độ dài tối thiểu 32 byte, độ hỗn loạn Shannon Entropy, cảnh báo trùng secret mặc định trong môi trường dev).

Lộ trình 2 bước cho jwt-auth-auditor:

Bước 1: Dựng lõi JWT Static & Config Auditor (audit <jwt>, audit-secret <secret>, và demo tự tạo mẫu JWT tốt/xấu để kiểm chứng ngay).
Bước 2: Bổ sung kiểm tra JWKS endpoint (reqwest) và xuất báo cáo kiểm toán định dạng JSON để tích hợp vào pipeline CI/CD.
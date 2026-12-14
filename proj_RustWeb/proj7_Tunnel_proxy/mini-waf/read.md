Sang Project 17 (Nhóm 7): mini-waf (Web Application Firewall — Reverse Proxy).

Kiến trúc: Khách không gọi thẳng vào Web App mà phải đi qua mini-waf (cổng 18081). Mọi request (URI, Header, Body) đều bị WAF soi trước; hợp lệ mới được chuyển tiếp (Reverse Proxy) vào backend (cổng 13001).

Lộ trình 3 bước:

Bước 1: Dựng Reverse Proxy (axum + reqwest) đứng chắn trước backend, chuyển tiếp trọn vẹn Method, Path, Query, Headers và Body.

Bước 2: Gắn WAF Engine — soi URL/Query/Headers/Body để chặn (403 Forbidden) các đòn tấn công SQLi, XSS, Path Traversal (../) và Bot/Scanner (sqlmap, nikto, curl...).

Bước 3: Nâng cấp Luật động (Dynamic Rules) & Attack Log — thêm API quản trị /_waf/block-ip và /_waf/logs để chặn nóng IP/từ khóa không cần restart server, đồng thời ghi nhật ký tấn công ra file JSONL.

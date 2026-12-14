- Nhóm 7: Hạ tầng Web, Tunneling & Bảo mật (Networking tầng thấp)
Đụng thẳng vào tầng HTTP/TCP/TLS với hyper, rustls hoặc framework proxy pingora của Cloudflare.

Gợi ý 12 — mini-ngrok (HTTP/TCP Tunnel): Tạo đường hầm phơi bày web server đang chạy ở localhost ra internet thông qua một relay server công khai, tự xử lý multiplex kết nối và mã hóa TLS bằng rustls.

Gợi ý 13 — mini-waf (Web Application Firewall): Reverse Proxy đứng chắn trước web app, tự phân tích header/body để chặn tấn công cơ bản (SQLi, XSS, path traversal), chặn bot theo luật động và ghi log tấn công.

# ---
cargo new mini-ngrok
cd mini-ngrok
mkdir src\bin

- 
cargo new mini-waf
cd mini-waf
mkdir src\bin
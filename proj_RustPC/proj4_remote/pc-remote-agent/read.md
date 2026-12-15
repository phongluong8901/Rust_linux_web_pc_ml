Sang Nhóm 4 (RustPC — Điều khiển PC từ xa) với Project: pc-remote-agent (tokio + axum + xcap + enigo + sysinfo).

Lộ trình 3 bước cho pc-remote-agent:

Bước 1: Dựng Web Server bằng tokio + axum có giao diện Dashboard HTML/JS (mở được trên trình duyệt PC hoặc điện thoại cùng Wi-Fi): xem ảnh màn hình live (/api/screen nén JPEG) và chỉ số CPU / RAM (/api/stats) cập nhật liên tục.

Bước 2: Tích hợp WebSocket + enigo để click chuột trực tiếp lên ảnh màn hình từ trình duyệt/điện thoại và gõ phím từ xa theo thời gian thực.

Bước 3: Thêm chạy lệnh hệ thống từ xa (Remote Shell) + bảo mật bằng mã PIN / Token để chặn người lạ trong cùng mạng Wi-Fi.
Thêm Project 2 (Nhóm 4 — RustPC): remote-fleet (tokio + axum + tokio-tungstenite + sysinfo) — hệ thống giám sát và điều khiển nhiều máy tính cùng lúc (Windows, Ubuntu, Orange Pi...) theo mô hình Master–Worker (Reverse WebSocket).

Điểm khác biệt so với pc-remote-agent: thay vì phải mở cổng trên từng máy con, các Worker sẽ chủ động kết nối ngược (Reverse WebSocket) về 1 máy Master trung tâm — vượt qua NAT/Firewall dễ dàng và quản lý cả dàn máy trên 1 Dashboard duy nhất.

Lộ trình 3 bước cho remote-fleet:

Bước 1: Dựng cả 2 chế độ master và worker trong cùng 1 project: nhiều Worker chủ động kết nối ngược về Master, gửi Heartbeat (tên máy, OS, CPU%, RAM%) mỗi 2 giây và hiển thị trạng thái Online trên Web Dashboard.

Bước 2: Gửi lệnh hệ thống từ xa (exec_task) từ Dashboard Master xuống từng Worker cụ thể (hoặc chạy đồng loạt trên tất cả các máy) và nhận kết quả trả về theo thời gian thực.

Bước 3: Tự động kết nối lại (auto-reconnect) khi rớt mạng hoặc Master khởi động lại + bảo mật bằng API Key xác thực Worker.
Sang Project 2 (Nhóm 3 — RustPC): lan-drop (eframe + rfd + std::net::TcpListener/TcpStream) — ứng dụng Desktop GUI gửi/nhận file tốc độ cao trực tiếp qua mạng LAN (không qua server trung gian, không giới hạn dung lượng).

Lộ trình 3 bước cho lan-drop:

Bước 1: Dựng giao diện GUI 2 chế độ Nhận (TCP Server) & Gửi (TCP Client), truyền file theo luồng 64KB/chunk qua giao thức nhị phân gọn nhẹ (độ dài tên + tên file + kích thước + dữ liệu) và xem log trực tiếp.

Bước 2: Thêm thanh tiến độ (ProgressBar), đo tốc độ truyền thực tế (MB/s), hỗ trợ kéo-thả file vào cửa sổ để gửi nhanh và tự hiển thị địa chỉ IP LAN của máy.

Bước 3: Tự động dò tìm máy đang bật lan-drop trong cùng mạng LAN (UDP Broadcast) để bấm chọn trực tiếp mà không cần gõ tay địa chỉ IP.
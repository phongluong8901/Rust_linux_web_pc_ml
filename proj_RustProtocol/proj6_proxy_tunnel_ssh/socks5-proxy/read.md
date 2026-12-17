Bắt đầu Nhóm 6 (Proxy, Tunneling & Điều khiển từ xa) với Project 1: socks5-proxy (tokio) — tự viết máy chủ SOCKS5 Proxy chuẩn RFC 1928 thuần Rust, test trực tiếp được bằng curl.exe hoặc trình duyệt.
Lộ trình 3 bước cho socks5-proxy:
Bước 1: Hiện thực SOCKS5 Handshake (chế độ không xác thực 0x00), lệnh CONNECT (TCP) hỗ trợ đủ 3 loại địa chỉ đích (IPv4, Domain Name, IPv6) và chuyển tiếp dữ liệu 2 chiều tốc độ cao bằng copy_bidirectional.
Bước 2: Bổ sung xác thực Username/Password chuẩn RFC 1929 (Method 0x02) kèm ghi log lưu lượng (bytes in/out) của từng phiên kết nối.
Bước 3: Hiện thực UDP ASSOCIATE (CMD 0x03) — mở cổng UDP relay và đóng/mở khung SOCKS5 UDP Header để chuyển tiếp gói tin UDP (dùng cho DNS, QUIC/HTTP3, game).
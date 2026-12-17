Sang Project 2 của Nhóm 10 (VPN, Mật mã Giao vận & Mạng Tầng Thấp): mini-vpn-tun (tun-rs + tokio + snow) — tạo card mạng ảo TUN (Layer 3), bắt gói IP thô từ hệ điều hành, mã hóa đầu cuối bằng Noise Protocol Framework và đẩy qua UDP sang máy bên kia (mô hình WireGuard thu nhỏ).
Lộ trình 2 bước cho mini-vpn-tun:
Bước 1: Khởi tạo giao diện ảo Layer 3 TUN (10.200.0.1/24 ở phía Server và 10.200.0.2/24 ở phía Client), bắt tay Noise XX (Noise_XX_25519_ChaChaPoly_BLAKE2s), mã hóa từng gói IP thô đọc từ TUN rồi gửi qua UDP, đồng thời nhận gói UDP từ peer, giải mã và ghi ngược vào TUN.
Bước 2: Bổ sung bộ phân tích Header IPv4 (in địa chỉ nguồn/đích, giao thức ICMP/TCP/UDP, kích thước gói), tự động cập nhật địa chỉ UDP của peer (hỗ trợ đổi IP/NAT roaming) và in thống kê lưu lượng TX/RX.
Lưu ý quyền hạn & driver:
Trên Linux (Ubuntu / Orange Pi): cần quyền root hoặc CAP_NET_ADMIN (sudo setcap cap_net_admin+ep ./target/debug/mini-vpn-tun hoặc chạy sudo cargo run ...) và module tun (sudo modprobe tun).
Trên Windows: cần chạy PowerShell với quyền Administrator; feature wintun-embed của tun-rs giúp nhúng sẵn Wintun DLL cho target MSVC x86_64.
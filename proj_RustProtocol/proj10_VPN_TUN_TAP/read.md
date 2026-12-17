- Nhóm 10: VPN, Mật mã Giao vận & Mạng Tầng Thấp (Noise, TUN/TAP, L2/L3)
Đi xuống tầng hệ điều hành, card mạng ảo và tự xây kênh mã hóa đầu cuối.
noise-encrypted-chat (snow + tokio): Hiện thực bắt tay mật mã Noise Protocol Framework (nền tảng của WireGuard và WhatsApp) để tự dựng kênh truyền mã hóa đầu cuối không cần chứng chỉ X.509 phức tạp.
mini-vpn-tun (tun + tokio + snow): Tạo card mạng ảo TUN (Layer 3), bắt gói IP thô từ hệ điều hành, mã hóa rồi đẩy qua UDP sang máy bên kia (mô hình WireGuard thu nhỏ).
packet-sniffer-l2 (pnet / pcap): Bắt và giải mã trực tiếp frame Ethernet (L2) → IPv4/IPv6 (L3) → TCP/UDP (L4) ngay từ card mạng, lọc theo cổng/IP tương tự tcpdump.

# ---
cargo new noise-encrypted-chat
cd noise-encrypted-chat

- 
cargo new mini-vpn-tun
cd mini-vpn-tun
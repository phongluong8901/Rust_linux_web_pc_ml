Sang Project 3 (project cuối cùng của Nhóm 10 — VPN, Mật mã Giao vận & Mạng Tầng Thấp): packet-sniffer-l2 (pnet) — bắt và giải mã trực tiếp từng khung Ethernet (L2) $\rightarrow$ IPv4/IPv6 (L3) $\rightarrow$ TCP/UDP/ICMP (L4) ngay từ card mạng, tương tự tcpdump.
Lộ trình 2 bước cho packet-sniffer-l2:
Bước 1: Liệt kê toàn bộ card mạng (list), mở kênh DataLink L2 trên card mạng được chọn, bóc tách tuần tự Ethernet $\rightarrow$ IPv4/IPv6 $\rightarrow$ TCP/UDP/ICMP (kèm cờ TCP SYN/ACK/FIN/RST/PSH) và in ra terminal theo thời gian thực.
Bước 2: Bổ sung bộ lọc tương tự tcpdump (--ip, --port, --proto), in Hex/ASCII dump của payload và bảng thống kê lưu lượng theo giao thức.
Lưu ý môi trường build/chạy L2:
Trên Linux (Ubuntu / Orange Pi): chạy trực tiếp với sudo cargo run -- sniff <ten_card> (ví dụ eth0, ens33, lo).
Trên Windows: cần cài Npcap (tích chọn Install Npcap in WinPcap API-compatible Mode), tải Npcap SDK và trỏ biến môi trường $env:LIB = "C:\path\to\npcap-sdk\Lib\x64;$env:LIB" trước khi cargo build, sau đó chạy PowerShell với quyền Administrator.
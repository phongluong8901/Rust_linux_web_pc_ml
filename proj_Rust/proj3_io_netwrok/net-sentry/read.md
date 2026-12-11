Bắt đầu Project 4 (Project cuối): net-sentry — Bộ giám sát lưu lượng mạng & Phát hiện Port Scan (Packet Sniffer / Mini-NIDS).

Lộ trình 4 bước thực chiến:

Bước 1: Liệt kê card mạng (pcap::Device), mở luồng bắt gói tin trực tiếp từ driver Npcap và bóc tách zero-copy Ethernet Header (14 bytes) để phân loại giao thức tầng 2 (IPv4, ARP, IPv6).

Bước 2: Bóc tách IPv4 Header (dùng phép toán bit & 0x0F đọc IHL tính độ dài header động) và TCP / UDP Header (cổng nguồn/đích, cờ TCP SYN, ACK, FIN, RST).

Bước 3: Tự giải mã gói tin DNS Query (UDP port 53) từ lát cắt byte thô (&[u8]) để theo dõi thời gian thực máy đang phân giải tên miền nào.

Bước 4: Bộ phát hiện Port Scan (TCP SYN Scan) theo cửa sổ thời gian trượt và xuất nhật ký cảnh báo chuẩn JSONL (net_sentry_alerts.jsonl) để ghép nối với win-watch.

# ---
Chuẩn bị môi trường Windows (bắt buộc trước khi build pcap)
Vì net-sentry đọc gói tin thô trực tiếp từ card mạng qua driver Npcap, bạn cần có sẵn Npcap (runtime) và Npcap SDK (file .lib để Rust linker liên kết):

Npcap Runtime: Cài Npcap (nếu đã cài Wireshark thì máy đã có sẵn; khi cài nhớ tick chọn "Install Npcap in WinPcap API-compatible Mode").

Npcap SDK: Tải bản zip Npcap SDK từ trang chủ npcap.com, giải nén (ví dụ vào C:\npcap-sdk) và trỏ biến môi trường LIB trước khi chạy cargo:

PowerShell


$env:LIB = "C:\npcap-sdk\Lib\x64;$env:LIB"

# ---

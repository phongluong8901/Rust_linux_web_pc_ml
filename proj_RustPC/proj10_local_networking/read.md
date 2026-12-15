- Nhóm 10: Mạng Tầng thấp, Bắt gói tin & Chặn quảng cáo (Local Networking)
Can thiệp trực tiếp vào lưu lượng mạng ra/vào máy tính.

mini-pihole (tokio + UDP/DNS): Chạy một DNS Server cục bộ ngay trên PC; tự động chặn các tên miền quảng cáo/tracking theo file blocklist và chuyển tiếp các tên miền sạch ra 1.1.1.1.

net-sniffer (pnet / pcap): Bắt và phân tích gói tin mạng (TCP/UDP/ICMP/HTTP) đi qua card Wi-Fi/Ethernet theo thời gian thực — giống Wireshark thu nhỏ trong Terminal.

fast-port-scanner (tokio): Quét hàng nghìn cổng TCP trên mạng LAN trong vài giây bằng async concurrency để kiểm tra thiết bị và dịch vụ đang mở.

# ---
cargo new mini-pihole
cd mini-pihole

- 
cargo new net-sniffer
cd net-sniffer

- 
cargo new fast-port-scanner
cd fast-port-scanner
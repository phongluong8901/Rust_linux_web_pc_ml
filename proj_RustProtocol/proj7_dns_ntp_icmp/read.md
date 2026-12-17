- Nhóm 7: Hạ tầng Mạng Lõi & Khám phá (DNS, NTP, ICMP)
Hiểu sâu cách mạng Internet tự định vị, đồng bộ thời gian và chẩn đoán kết nối ở mức gói tin nhị phân.
mini-dns-server (tokio::net::UdpSocket + bytes): Tự parse và encode gói tin DNS (RFC 1035), xử lý nén tên miền (label compression), lưu cache theo TTL và forward truy vấn lên 1.1.1.1 / 8.8.8.8 — test trực tiếp bằng nslookup hoặc dig.
ntp-time-client (tokio + byteorder): Hiện thực NTPv4 qua UDP để đồng bộ thời gian chính xác tới mili-giây, tự tính độ trễ khứ hồi (round-trip delay) và độ lệch đồng hồ (clock offset).
icmp-ping-traceroute (socket2 / pnet): Dùng Raw Socket tự tạo gói ICMP Echo Request/Reply, tính IPv4/ICMP Checksum thủ công và tăng dần TTL để dựng công cụ traceroute.

# ---
cargo new mini-dns-server
cd mini-dns-server

- 
cargo new ntp-time-client
cd ntp-time-client

- 
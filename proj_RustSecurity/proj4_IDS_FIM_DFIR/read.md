- Nhóm 4: Phát hiện Xâm nhập, Giám sát Toàn vẹn & SIEM (IDS, FIM & DFIR)
Chuyển từ việc "bắt gói tin" sang phát hiện bất thường và tương quan sự kiện bảo mật.
mini-nids-engine (pnet hoặc pcap + aho-corasick + dashmap): Nâng cấp trực tiếp từ packet-sniffer-l2 (Nhóm 10) thành bộ phát hiện xâm nhập thụ động — cảnh báo port scan (tỷ lệ SYN bất thường), DNS bất thường (độ dài label/entropy cao nghi tunneling) và khớp mẫu chữ ký trên payload.
file-integrity-monitor (notify + blake3 + rusqlite): Công cụ FIM giám sát thư mục cấu hình/file thực thi theo thời gian thực, đối chiếu baseline băm BLAKE3 (dạng Merkle tree thư mục) để phát hiện sửa nội dung, thêm/xóa hoặc đổi quyền.
mini-siem-correlator (tokio + evtx + serde_json + regex): Bộ thu thập và tương quan log từ Windows Event Log (.evtx) hoặc syslog/auth log Linux theo tập luật đơn giản (kiểu Sigma) — gom chuỗi đăng nhập thất bại liên tiếp, bật/tắt dịch vụ lạ và xuất cảnh báo.

# ---
cargo new mini-nids-engine
cd mini-nids-engine

# ---
cargo new file-integrity-monitor
cd file-integrity-monitor

- 
cargo new mini-siem-correlator
cd mini-siem-correlator
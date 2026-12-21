Bắt đầu Nhóm 4 (Phát hiện Xâm nhập, Giám sát Toàn vẹn & SIEM) với Project 1: mini-nids-engine (pnet_packet + aho-corasick + dashmap) — nâng cấp từ việc bắt gói tin thô thành bộ phát hiện xâm nhập thụ động (NIDS) phân tích xuyên suốt tầng L2 $\rightarrow$ L7:

Phát hiện Port Scan (DashMap): Theo dõi số cổng đích khác nhau nhận gói TCP SYN (không có ACK) từ cùng một IP nguồn trong cửa sổ thời gian trượt.
Phát hiện DNS Tunneling (Shannon Entropy): Giải mã tên miền trong truy vấn DNS (UDP/53), cảnh báo khi độ dài label/tên miền bất thường hoặc độ hỗn loạn (entropy) cao.
Khớp chữ ký tấn công đa mẫu (Aho-Corasick): Quét payload TCP/UDP tốc độ cao theo nhiều chữ ký cùng lúc (SQLi, Shellshock, Reverse Shell, Path Traversal).

Lộ trình 2 bước cho mini-nids-engine:

Bước 1: Dựng lõi NIDS Engine thuần Rust (dùng pnet_packet nên build thẳng trên Windows/Linux không cần cài Npcap SDK), hỗ trợ đọc file .pcap chuẩn Wireshark/tcpdump và tích hợp chế độ demo tự phát gói tin L2–L7 giả lập (normal + SYN scan + DNS tunneling + SQLi/Reverse Shell) để kiểm chứng ngay.
Bước 2: Bổ sung xuất cảnh báo định dạng JSON Lines (.jsonl) chuẩn SIEM, nạp tập luật chữ ký động từ file cấu hình và bổ sung phát hiện HTTP/TLS Beacon (C2) theo chu kỳ kết nối.
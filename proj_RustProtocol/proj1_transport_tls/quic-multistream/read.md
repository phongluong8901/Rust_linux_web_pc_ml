Sang Project 3 (project cuối của Nhóm 1 — Transport, Framing & TLS): quic-multistream (quinn + rcgen) — truyền tải dữ liệu qua QUIC (UDP + TLS 1.3), nền tảng của HTTP/3.
Lộ trình 3 bước cho quic-multistream:
Bước 1: Tự sinh chứng chỉ self-signed bằng rcgen, dựng QUIC Server & Client bằng quinn (chạy trên UDP + TLS 1.3), mở 1 Bidirectional Stream gửi/nhận dữ liệu.
Bước 2: Mở nhiều Stream độc lập song song trên cùng 1 kết nối QUIC để chứng minh khả năng tránh Head-of-Line (HoL) Blocking (stream xử lý chậm không làm nghẽn stream nhanh).
Bước 3: Tích hợp thêm kênh Unreliable Datagram (send_datagram / read_datagram) chạy song song với các Reliable Streams (dùng cho telemetry, video, game thời gian thực).
Sang Project 3 (project cuối của Nhóm 2 — Web & Giao thức Thời gian thực): http3-webtransport-lab (quinn + h3 + h3-quinn) — dựng máy chủ và máy khách HTTP/3 thuần Rust chạy trên QUIC (UDP + TLS 1.3), đo benchmark so sánh độ trễ với HTTP/1.1 và thử nghiệm truyền luồng kiểu WebTransport.
Lộ trình 3 bước cho http3-webtransport-lab:
Bước 1: Dựng HTTP/3 Server & Client thuần Rust bằng quinn + h3 + h3-quinn, cấu hình ALPN h3 trên TLS 1.3 và định tuyến các endpoint cơ bản (/, /ping).
Bước 2: Chạy song song HTTP/1.1 Server (TCP) và HTTP/3 Server (UDP/QUIC), viết bộ Benchmark độ trễ (p50 / p95 / tổng thời gian) gửi đồng loạt nhiều request để so sánh trực tiếp hai giao thức.
Bước 3: Tích hợp thêm kênh song công + Datagram kiểu WebTransport chạy song song với HTTP/3 trên cùng một kết nối QUIC.
Bắt đầu Nhóm 7 (Hạ tầng Web, Tunneling & Bảo mật) với mini-ngrok trước, sau đó ta làm tiếp mini-waf.

Cơ chế cốt lõi của ngrok: thay vì bắt người dùng mở port router (NAT), Agent chạy ở máy local sẽ chủ động mở kết nối ngược (outbound TCP) ra Relay Server công khai. Khi có khách truy cập vào Relay, Relay sẽ bơm thẳng dữ liệu TCP qua đường hầm đó về máy local.

Lộ trình 3 bước cho mini-ngrok:

Bước 1: Dựng đường hầm Reverse TCP Tunnel cơ bản (relay + agent + local_app) dùng tokio::io::copy_bidirectional.

Bước 2: Nâng cấp Multiplexing (yamux) — mở hàng trăm luồng HTTP song song chỉ trên 1 kết nối TCP duy nhất giữa Agent và Relay.

Bước 3: Mã hóa toàn bộ đường hầm bằng TLS (tokio-rustls + rcgen) để chống nghe lén khi đi qua Internet.
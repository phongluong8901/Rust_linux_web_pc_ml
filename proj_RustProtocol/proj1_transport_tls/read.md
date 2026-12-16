- Nhóm 1: Tầng Giao vận & Đóng gói khung (Transport, Framing & TLS)
Nắm vững cách biến luồng byte thô thành gói tin có cấu trúc, mã hóa và đa luồng không nghẽn cổ chai.
custom-frame-codec (tokio + tokio-util + bytes): Tự thiết kế giao thức nhị phân (Header: Magic + Version + Type + Length + CRC32 + Payload), cài đặt Encoder/Decoder chống dính gói (TCP sticky packets), kèm cơ chế Heartbeat (Ping/Pong).
mtls-echo-proxy (tokio-rustls + rcgen): Tự sinh chứng chỉ CA/Client/Server bằng rcgen, dựng TCP Proxy xác thực 2 chiều (mTLS — TLS 1.3) để chỉ các client có chứng chỉ hợp lệ mới được kết nối.
quic-multistream (quinn + rcgen): Truyền tải dữ liệu qua QUIC (UDP + TLS 1.3), mở đồng thời nhiều stream độc lập trên cùng 1 kết nối (tránh Head-of-Line blocking) và gửi thêm gói Datagram không tin cậy.

# ---
cargo new custom-frame-codec
cd custom-frame-codec

- 
cargo new mtls-echo-proxy
cd mtls-echo-proxy

- 
cargo new quic-multistream
cd quic-multistream
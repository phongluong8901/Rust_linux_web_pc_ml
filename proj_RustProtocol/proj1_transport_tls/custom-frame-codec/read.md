Bắt đầu Nhóm 1 (Rust Protocol — Tầng Giao vận & Đóng gói khung) với Project 1: custom-frame-codec (tokio + tokio-util + bytes) — tự thiết kế giao thức nhị phân và cài đặt Encoder/Decoder chống dính gói (TCP sticky packets) và phân mảnh gói (fragmented packets).
Lộ trình 3 bước cho custom-frame-codec:
Bước 1: Thiết kế cấu trúc khung nhị phân 12-byte Header + Payload (Magic 2B | Version 1B | Type 1B | Length 4B | CRC32 4B | Payload), cài đặt Encoder/Decoder bằng tokio-util::codec + bytes và viết bài kiểm thử mô phỏng dính gói, rách gói, sai CRC32.
Bước 2: Dựng TCP Server & Client bất đồng bộ (tokio) bọc TcpStream qua Framed::new(stream, FrameCodec) để gửi/nhận đồng thời nhiều loại frame (Data, Ack, Error).
Bước 3: Tích hợp Heartbeat (Ping/Pong) và cơ chế Idle Timeout bằng tokio::select! để tự động phát hiện và ngắt kết nối chết.

# ---
Bước 1: Thiết kế Binary Frame & Cài đặt Encoder/Decoder chống dính gói
Cấu trúc gói tin (Big-Endian):
+-----------+---------+--------+------------+-----------+-----------------+
| Magic(2B) | Ver(1B) | Typ(1B)| Length(4B) | CRC32(4B) | Payload (N B)   |
|  0xCAFE   |   0x01  | 1..4   |     u32    |    u32    |   bytes...      |
+-----------+---------+--------+------------+-----------+-----------------+
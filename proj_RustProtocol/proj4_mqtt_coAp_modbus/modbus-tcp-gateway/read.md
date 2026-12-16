Sang Project 3 (project cuối của Nhóm 4 — Giao thức IoT, Nhúng & Công nghiệp): modbus-tcp-gateway (tokio) — tự viết Modbus TCP Server (Slave/PLC mô phỏng) & Client (Master) thuần Rust từ tầng byte nhị phân (MBAP Header 7 byte + PDU), không cần dùng crate Modbus ngoài.
Lộ trình 3 bước cho modbus-tcp-gateway:
Bước 1: Xây dựng bộ đóng/mở khung Modbus TCP (MBAP Header + PDU) trên TCP, hiện thực FC03 (Read Holding Registers), FC06 (Write Single Register) và mã lỗi Exception Response chuẩn Modbus (0x01, 0x02, 0x03).
Bước 2: Bổ sung FC16 (Write Multiple Registers) và FC01/FC05 (Read/Write Coils) để điều khiển ngõ ra số (Relay/DO).
Bước 3: Nâng cấp thành Modbus TCP Polling Client / Gateway tự động quét định kỳ nhiều thanh ghi từ PLC/Slave và phát hiện thay đổi trạng thái.
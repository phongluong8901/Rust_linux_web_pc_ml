Sang Project 2 (Nhóm 6 — RustPC): ble-scanner (btleplug + tokio) — công cụ quét thiết bị Bluetooth Low Energy (BLE) xung quanh PC, đo cường độ tín hiệu (RSSI), đọc dịch vụ GATT và theo dõi pin thiết bị.

Lộ trình 3 bước cho ble-scanner:

Bước 1: Kết nối card Bluetooth của PC bằng btleplug, quét toàn bộ thiết bị BLE xung quanh trong vài giây (scan [giây]), lấy tên, địa chỉ MAC, cường độ tín hiệu RSSI (dBm) và sắp xếp từ gần nhất đến xa nhất.

Bước 2: Kết nối trực tiếp vào 1 thiết bị BLE (inspect <tên_hoặc_MAC>), liệt kê toàn bộ GATT Services & Characteristics và tự động đọc % Pin (Battery Service 0x2A19) nếu thiết bị hỗ trợ.

Bước 3: Chế độ theo dõi trực tiếp (watch [từ_khóa]) — quét liên tục theo thời gian thực để làm radar đo khoảng cách gần/xa theo RSSI.
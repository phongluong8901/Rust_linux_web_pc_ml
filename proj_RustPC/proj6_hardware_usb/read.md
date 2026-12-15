- Nhóm 6: Giao tiếp Phần cứng, Cổng Serial & Thiết bị Ngoại vi (Hardware & USB)
Biến PC thành trạm điều khiển thiết bị ngoài qua cổng COM, USB HID và Bluetooth.

serial-monitor (serialport + ratatui): Công cụ đọc/ghi cổng COM (UART) thay thế PuTTY/Arduino Serial Monitor — hỗ trợ lọc log theo màu, tự động kết nối lại khi rút cắm USB và ghi log ra file.

ble-scanner (btleplug + tokio): Quét các thiết bị Bluetooth Low Energy (BLE) xung quanh PC, đọc cường độ tín hiệu (RSSI), dịch vụ GATT và theo dõi pin thiết bị.

hid-macro-pad (hidapi): Đọc trực tiếp gói tin thô từ bàn phím phụ, tay cầm chơi game hoặc thiết bị USB HID để gán chức năng riêng trên PC.

# ---
cargo new serial-monitor
cd serial-monitor

- 
cargo new ble-scanner
cd ble-scanner

- 
cargo new hid-macro-pad
cd hid-macro-pad
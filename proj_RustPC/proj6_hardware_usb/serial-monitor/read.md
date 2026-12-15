Sang Nhóm 6 (RustPC — Giao tiếp Phần cứng, Cổng Serial & Thiết bị Ngoại vi) với Project 1: serial-monitor (serialport + ratatui) — công cụ đọc/ghi cổng COM (UART) gọn nhẹ thay thế PuTTY / Arduino Serial Monitor.

Lộ trình 3 bước cho serial-monitor:

Bước 1: Liệt kê các cổng COM/USB đang cắm trên máy (list), kết nối vào cổng UART với tốc độ baud tùy chọn (open COM3 115200), đọc luồng log thời gian thực và gửi lệnh 2 chiều từ bàn phím.

Bước 2: Gắn ratatui + crossterm để dựng giao diện TUI chuyên nghiệp: tô màu log tự động (ERROR đỏ, WARN vàng, OK/INFO xanh), khung nhập lệnh gửi trực tiếp và lọc log theo từ khóa.

Bước 3: Thêm cơ chế tự động kết nối lại (Auto-Reconnect) khi rút/cắm cáp USB hoặc nạp lại firmware + bấm phím L để ghi log ra file .txt kèm timestamp.
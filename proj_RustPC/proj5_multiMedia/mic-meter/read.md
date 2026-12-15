Sang Nhóm 5 (RustPC — Âm thanh, Webcam & Đa phương tiện) với Project 1: mic-meter (cpal + ratatui) — thu âm trực tiếp từ micro theo thời gian thực, tính biên độ âm thanh (dB) và vẽ VU-meter / sóng âm ngay trên Terminal.

Lộ trình 3 bước cho mic-meter:

Bước 1: Kết nối card âm thanh bằng cpal, liệt kê các thiết bị micro, thu luồng âm thanh PCM thời gian thực, tính RMS & dB và in thanh VU-meter trực tiếp ra console để kiểm tra micro.

Bước 2: Gắn ratatui + crossterm để dựng giao diện TUI chuyên nghiệp gồm thanh VU-meter đổi màu (Xanh → Vàng → Đỏ), biểu đồ sóng âm (Sparkline) chạy mượt 30 FPS và vạch giữ đỉnh (Peak Hold).

Bước 3: Thêm tính năng bấm phím R để ghi âm trực tiếp ra file .wav (hound) và bấm Tab để chuyển đổi qua lại giữa các micro trên máy.
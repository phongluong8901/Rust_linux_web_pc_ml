Sang Project 2 (Nhóm 2 — RustPC): smart-capture (xcap + image) — công cụ chụp ảnh màn hình / cửa sổ tốc độ cao, tự cắt vùng (crop), đóng dấu thời gian/watermark và nén lưu ra PNG/JPEG.

Lộ trình 3 bước cho smart-capture:

Bước 1: Liệt kê danh sách màn hình (Monitor::all()) và chụp toàn màn hình lưu ra file .png kèm dấu thời gian.

Bước 2: Chụp từng cửa sổ ứng dụng cụ thể theo tên (Window::all()), cắt vùng ảnh (--crop x,y,w,h) và nén lưu ra JPEG với mức chất lượng tùy chỉnh (--quality).

Bước 3: Chế độ chụp liên tục (timelapse) theo chu kỳ (--interval) + vẽ khung viền / thanh dấu bản quyền (watermark) trực tiếp lên ảnh.
- Nhóm 2: Tự động hóa PC, Phím tắt & Màn hình (PC Automation)
Khai thác các crate điều khiển chuột, bàn phím và chụp màn hình tốc độ cao.

auto-macro (enigo + rdev): Lắng nghe thao tác chuột/bàn phím toàn cục (Global Hook), ghi lại kịch bản thao tác lặp lại và phát lại tự động bằng phím tắt.

smart-capture (xcap + image): Chụp ảnh màn hình hoặc từng cửa sổ cụ thể ở tốc độ cao, tự động cắt (crop), đóng dấu thời gian/watermark và nén lưu ra PNG/JPEG.

tray-launcher (tray-icon + global-hotkey): Ứng dụng chạy ẩn gọn dưới khay hệ thống (System Tray) của Windows, bấm tổ hợp phím toàn cục để kích hoạt nhanh script hoặc mở công cụ.

# ---
cargo new auto-macro
cd auto-macro

- 
cargo new smart-capture
cd smart-capture

- 
cargo new tray-launcher
cd tray-launcher
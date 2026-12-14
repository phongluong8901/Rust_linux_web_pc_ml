Sang Project 3 (project cuối của Nhóm 2 — RustPC): tray-launcher (tray-icon + global-hotkey + tao) — ứng dụng chạy ẩn dưới khay hệ thống (System Tray) của Windows, bấm chuột phải hoặc tổ hợp phím toàn cục để mở nhanh công cụ/script.

Lộ trình 3 bước cho tray-launcher:

Bước 1: Tạo biểu tượng chạy ẩn dưới khay hệ thống Windows bằng tray-icon + tao, tự sinh icon 32x32 bằng code (không cần file .ico/.png ngoài) và gắn menu chuột phải (Mo Notepad, Mo Calculator, Thoat).

Bước 2: Gắn global-hotkey để bấm tổ hợp phím toàn cục (vd: Ctrl + Alt + N, Ctrl + Alt + C) kích hoạt lệnh ngay cả khi đang ở bất kỳ cửa sổ nào.

Bước 3: Đọc danh sách lệnh và phím tắt từ file cấu hình ngoài (launcher.json), tự sinh menu khay hệ thống động và thêm nút Reload Config.
Sang Nhóm 7 (RustPC — Hệ điều hành Sâu & Bảo mật Cục bộ) với Project 1: win-window-manager (windows) — công cụ chạm thẳng vào Win32 API chính chủ Microsoft để liệt kê, chia bố cục (tiling), ẩn/hiện và ghim cửa sổ Always on Top bằng phím tắt toàn cục.

Lộ trình 3 bước cho win-window-manager:

Bước 1: Gọi trực tiếp Win32 API (EnumWindows, IsWindowVisible, GetWindowTextW, GetWindowRect, GetWindowThreadProcessId) để liệt kê toàn bộ cửa sổ đang mở kèm HWND, PID, tọa độ và kích thước.

Bước 2: Thêm lệnh chia bố cục Tiling (left, right, tl, tr, bl, br, max theo vùng làm việc không che Taskbar), ghim Always on Top (top / untop) và ẩn/hiện cửa sổ (hide / show).

Bước 3: Đăng ký phím tắt toàn cục (Global Hotkeys) bằng RegisterHotKey (Ctrl+Alt+Left/Right/Up/T) để chia nhanh cửa sổ đang focus (GetForegroundWindow) ở bất kỳ đâu trên Windows.
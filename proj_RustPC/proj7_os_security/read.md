- Nhóm 7: Hệ điều hành Sâu & Bảo mật Cục bộ (OS Internals & Security)
Chạm thẳng vào Windows API (windows crate chính chủ Microsoft) và mã hóa dữ liệu trên máy.

win-window-manager (windows): Liệt kê toàn bộ cửa sổ đang mở, tự động chia bố cục (tiling: nửa trái/nửa phải/4 góc), ẩn hiện cửa sổ hoặc ghim "Always on Top" bằng phím tắt.

file-vault (aes-gcm + argon2 + rpassword): Công cụ khóa và mã hóa file/thư mục cục bộ bằng mật khẩu (chuẩn AES-256-GCM), hỗ trợ kéo thả hoặc chạy qua CLI.

process-watchdog (sysinfo + windows): Giám sát 1 danh sách ứng dụng quan trọng; nếu app bị crash hoặc ăn quá mức RAM/CPU cho phép thì tự động ghi log và khởi động lại.

# ---
cargo new win-window-manager
cd win-window-manager

- 
cargo new file-vault
cd file-vault

- 
cargo new process-watchdog
cd process-watchdog
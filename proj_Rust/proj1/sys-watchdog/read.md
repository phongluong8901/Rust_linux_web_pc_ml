Sang Project 3: OS & System Automation (sys-watchdog — Trình giám sát & tự động hóa tiến trình hệ điều hành).

Mục tiêu cuối cùng của project này: Viết một công cụ chạy ngầm (giống nodemon kết hợp systemd mini) có khả năng tự động khởi chạy một ứng dụng con, đọc log theo thời gian thực, đo RAM/CPU, và tự động restart ngay lập tức khi ứng dụng bị crash hoặc khi bạn sửa file code.

Ta vẫn đi theo đúng nhịp 5 bước nhỏ, mỗi bước 15–20 dòng code:

Bước 1: Gọi lệnh hệ điều hành (std::process::Command) và xử lý khác biệt Windows vs Linux.

Bước 2: Chạy tiến trình ngầm (.spawn()), đọc log stdout từng dòng real-time, và tự hồi sinh (Auto-Restart) khi tiến trình chết.

Bước 3: Theo dõi sự kiện thay đổi file trực tiếp từ nhân OS (notify crate — không dùng vòng lặp sleep quét thủ công).

Bước 4: Đọc thông số CPU, RAM và danh sách tiến trình của máy (sysinfo crate).

Bước 5: Ghép cả 4 mảnh thành Process Watchdog & Live-Reload Automator hoàn chỉnh.

# --- 
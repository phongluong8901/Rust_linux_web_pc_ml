Sang Project 3 (project cuối của Nhóm 7 — RustPC): process-watchdog (sysinfo + windows) — dịch vụ giám sát các ứng dụng quan trọng trên PC; tự động phát hiện khi app bị crash, treo hoặc ngốn vượt ngưỡng RAM/CPU cho phép để ghi log và khởi động lại.
Lộ trình 3 bước cho process-watchdog:
Bước 1: Dùng sysinfo liệt kê tiến trình (list) và giám sát 1 ứng dụng mục tiêu (watch <tên_tiến_trình> <đường_dẫn_exe>): đo RAM (MB), CPU (%) liên tục và tự động khởi động lại ngay khi tiến trình biến mất (tắt hoặc crash).

Bước 2: Tích hợp trực tiếp windows crate (OpenProcess, TerminateProcess, CloseHandle) để cưỡng chế tắt tiến trình nếu vượt ngưỡng RAM (MB) hoặc CPU (%) tối đa, khởi động lại và ghi nhật ký ra file watchdog.log kèm timestamp.

Bước 3: Nạp danh sách nhiều ứng dụng cần giám sát đồng thời từ file cấu hình watchdog.json (serde + serde_json), mỗi app có ngưỡng RAM/CPU và tham số chạy riêng.
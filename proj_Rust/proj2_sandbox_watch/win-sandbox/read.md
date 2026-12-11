Bắt đầu Project 2: Windows Code Sandbox & Resource Limiter (win-sandbox).

Đây là cơ chế cô lập tiến trình tương đương cgroups + sandbox của Linux, dùng trực tiếp Windows Job Objects và Security Token của nhân NT — đúng lõi mà Chrome, Edge và các hệ thống chạy code AI trên Windows sử dụng.

Lộ trình 4 bước thực chiến:

Bước 1: Tạo Job Object, phóng tiến trình ở trạng thái treo (CREATE_SUSPENDED), nhốt vào Job (AssignProcessToJobObject) rồi mới cho chạy (ResumeThread), kèm cờ tự hủy cả cây tiến trình (KILL_ON_JOB_CLOSE).

Bước 2: Ép trần RAM cứng (ProcessMemoryLimit), chặn đẻ tiến trình con (ActiveProcessLimit = 1 chống fork-bomb) và giới hạn % CPU (JOBOBJECT_CPU_RATE_CONTROL_INFORMATION).

Bước 3: Hạ quyền bảo mật bằng Restricted Token (CreateRestrictedToken) + Low Integrity Level để tiến trình không sửa được file hệ thống hay Registry.

Bước 4: Thêm Timeout (tự giết tiến trình chạy quá giờ) và đọc thống kê tài nguyên thật (RAM đỉnh, thời gian CPU đã đốt) từ nhân Windows.
Bắt đầu Nhóm 8 (Bảo mật Hệ điều hành & Cô lập Tiến trình — OS Security & Sandboxing) với Project 1: linux-mini-sandbox (nix + landlock + seccompiler) — trình chạy tiến trình cô lập trực tiếp bằng cơ chế nhân Linux (chạy trên Ubuntu/Linux kernel $\ge 5.13$):

Giới hạn tài nguyên (rlimit qua nix): Khống chế thời gian CPU, số file mở tối đa và kích thước file ghi ra để chống fork/resource bomb.
Cô lập hệ thống tệp (Landlock LSM): Chỉ cấp quyền chỉ đọc (Read-Only) cho thư mục hệ thống (/usr, /bin, /lib, /lib64, /etc) và quyền đọc-ghi (Read-Write) cho duy nhất thư mục làm việc được chỉ định — chặn tuyệt đối truy cập vào /home, /root, /tmp hoặc ~/.ssh.
Chống leo thang đặc quyền (NO_NEW_PRIVS): Được Landlock tự động bật trước khi exec() tiến trình con, đảm bảo tiến trình con không thể dùng sudo/setuid.

Lộ trình 2 bước cho linux-mini-sandbox:

Bước 1: Dựng lõi cô lập bằng rlimit (nix) + Landlock LSM và chạy lệnh mục tiêu qua Command::exec().
Bước 2: Bổ sung bộ lọc lời gọi hệ thống seccomp-bpf (seccompiler) (chặn ptrace, mount, reboot, tùy chọn --no-net chặn socket/connect) để khóa chặt bề mặt tấn công kernel.
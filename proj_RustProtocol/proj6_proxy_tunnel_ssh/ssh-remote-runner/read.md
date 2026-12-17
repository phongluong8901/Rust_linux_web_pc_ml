Sang Project 3 (project cuối của Nhóm 6 — Proxy, Tunneling & Điều khiển từ xa): ssh-remote-runner (russh) — tự viết SSH Server & SSH Client thuần Rust để mở phiên thực thi lệnh từ xa không cần gọi binary ssh của hệ điều hành (và có thể dùng chính lệnh ssh của Windows/Linux để kết nối ngược vào Server Rust này).
Lộ trình 3 bước cho ssh-remote-runner:
Bước 1: Dựng SSH Server & SSH Client thuần Rust bằng russh + russh-keys: xác thực Password, mở kênh session, gửi lệnh exec và nhận luồng stdout/stderr cùng exit_status.
Bước 2: Nâng cấp xác thực Public Key (Ed25519) không cần mật khẩu (tự sinh cặp khóa, xác minh chữ ký phía Server).
Bước 3: Mở rộng thành Multi-Host Runner (chạy đồng thời 1 lệnh trên nhiều SSH Server cùng lúc bằng tokio::spawn và gom kết quả).
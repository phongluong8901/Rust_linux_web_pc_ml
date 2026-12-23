- Nhóm 8: Bảo mật Hệ điều hành & Cô lập Tiến trình (OS Security & Sandboxing)
Khai thác cơ chế bảo vệ sâu của kernel Linux và phân quyền Windows.
linux-mini-sandbox (nix + landlock + seccompiler): Bộ chạy tiến trình cô lập trên Linux kết hợp giới hạn quyền truy cập file bằng Landlock LSM, lọc lời gọi hệ thống bằng seccomp-bpf và giới hạn tài nguyên (rlimit/namespaces).
proc-anomaly-hunter (procfs trên Linux / windows-sys trên Windows): Trình quét tiến trình hệ thống tìm dấu hiệu bất thường như file thực thi đã bị xóa khỏi đĩa nhưng vẫn chạy (deleted binary), tiến trình chạy từ thư mục tạm (/tmp, %TEMP%) hoặc mở cổng lắng nghe lạ.
win-acl-hardening-audit (windows-sys + serde_json): Công cụ rà soát quyền NTFS/ACL của thư mục dịch vụ Windows, phát hiện cấu hình quyền ghi quá rộng (Everyone/Users có thể sửa binary/script hệ thống) hoặc đường dẫn service thiếu dấu ngoặc kép (unquoted service path).

# ---
cargo new linux-mini-sandbox
cd linux-mini-sandbox

- 
cargo new proc-anomaly-hunter
cd proc-anomaly-hunter

- 
cargo new win-acl-hardening-audit
cd win-acl-hardening-audit
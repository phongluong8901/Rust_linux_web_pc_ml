- Nhóm 11: Giao thức Ứng dụng Kinh điển & Hệ thống Tệp Mạng (SMTP, FTP, WebDAV)
Luyện kỹ năng viết máy trạng thái (State Machine) phức tạp và quản lý đa kênh kết nối.
mini-smtp-server (tokio): Hiện thực máy chủ nhận email SMTP (RFC 5321: EHLO, MAIL FROM, RCPT TO, DATA, STARTTLS) lưu thư ra file .eml cục bộ để test hệ thống gửi mail.
ftp-server-async (tokio): Viết FTP Server tách biệt 2 kết nối song song: Control Channel (port 21) và Data Channel (PASV), hỗ trợ USER/PASS, LIST, RETR, STOR.
webdav-file-server (hyper / axum): Mở rộng HTTP với các phương thức WebDAV (PROPFIND, MKCOL, MOVE, COPY, LOCK) để mount thư mục Rust thành một ổ đĩa mạng ngay trên Windows Explorer.

# ---
cargo new mini-smtp-server
cd mini-smtp-server

- 
cargo new ftp-server-async
cd ftp-server-async
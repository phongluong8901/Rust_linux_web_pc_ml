Sang Project 3 (Project cuối của Tầng 4): mini-rsync — Real-Time File Sync (notify, zstd, Rolling Hash Differential Sync).

Lộ trình của mini-rsync gồm 4 bước:

Bước 1: Theo dõi thư mục thời gian thực bằng notify (bắt sự kiện tạo/sửa/xóa file + chống lặp sự kiện debounce).

Bước 2: Thuật toán Rolling Hash (Adler-32 / rsync-style) + Strong Hash (blake3) để cắt block và chỉ tìm đúng phần byte bị thay đổi (Differential Sync).

Bước 3: Nén gói delta theo thời gian thực bằng zstd và ghép lại file đích (apply_delta) để kiểm chứng byte-by-byte.

Bước 4: Truyền gói delta nén qua mạng TCP (tokio::net) theo mô hình Client (Watcher) → Server (Receiver) thời gian thực.

# ---
cargo add blake3
cargo add zstd
cargo add tokio --features full

# ---

mini-rsync là một công cụ đồng bộ file thời gian thực theo phần chênh lệch (Real-Time Differential File Sync) viết bằng Rust — hoạt động theo đúng lõi thuật toán của rsync, Dropbox hay Syncthing.

Thay vì mỗi lần bạn sửa 1 dòng trong file 50MB lại phải gửi toàn bộ 50MB qua mạng, mini-rsync chỉ gửi đúng phần byte thay đổi:

Theo dõi thời gian thực (notify): Bắt ngay sự kiện tạo/sửa/xóa file từ OS với độ trễ mili-giây.

Tính phần chênh lệch (Rolling Hash + blake3): Cắt file thành từng block và trượt cửa sổ để tìm các đoạn giống file cũ — kể cả khi bạn chèn thêm dữ liệu vào giữa làm lệch toàn bộ vị trí phía sau. Như kết quả bạn vừa chạy: file ~54KB chỉ cần gửi 1.86KB (tiết kiệm 96.55% băng thông), xử lý xong trong 0.54ms và ghép lại khớp 100% từng byte.

Nén & truyền qua mạng (Bước 3 & 4 sắp tới): Nén gói delta bằng zstd rồi đẩy thẳng qua TCP sang máy đích (Windows/Linux) để ghép lại thành file hoàn chỉnh.

Ứng dụng thực tế
Đồng bộ code, file log, database SQLite hoặc model/dataset giữa máy trạm Windows và server Linux/Orange Pi mà không tốn băng thông upload lại từ đầu.

Backup tự động theo thời gian thực cho thư mục dự án hoặc cấu hình hệ thống với mức tiêu thụ RAM/CPU cực thấp.
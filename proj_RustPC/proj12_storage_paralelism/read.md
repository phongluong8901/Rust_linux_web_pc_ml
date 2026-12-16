- Nhóm 12: Lưu trữ, Nén & Đồng bộ Hiệu năng cao (Storage & Parallelism)
Tận dụng tối đa đa nhân CPU (rayon) và tốc độ I/O của Rust.

dedup-scanner (rayon + blake3 + walkdir): Quét toàn bộ ổ đĩa đa luồng, băm nội dung bằng blake3 (nhanh nhất hiện nay) để tìm và dọn sạch các file trùng lặp trong vài giây.

mini-rsync (tokio + blake3): Đồng bộ thư mục giữa 2 máy hoặc 2 ổ đĩa theo cơ chế chỉ gửi phần thay đổi (delta) thay vì copy lại cả file lớn.

fast-backup (tar + zstd): Công cụ nén sao lưu thư mục dự án tự động (bỏ qua target/, node_modules/), nén siêu nhanh bằng zstd và đặt lịch chạy định kỳ.

# ---
cargo new mini-rsync
cd mini-rsync

- 
cargo new fast-backup
cd fast-backup
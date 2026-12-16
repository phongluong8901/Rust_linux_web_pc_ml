Sang Project 3 (project cuối của Nhóm 12 — Storage & Parallelism): fast-backup (tar + zstd) — công cụ đóng gói và nén sao lưu thư mục dự án siêu nhanh bằng zstd đa luồng, tự động bỏ qua các thư mục rác build (target/, node_modules/, .git/, dist/).
Lộ trình 3 bước cho fast-backup:
Bước 1: Duyệt cây thư mục bằng walkdir (chặn không đi sâu vào target/, node_modules/, .git/ ngay từ đầu), đóng gói trực tiếp vào luồng tar và nén đa luồng bằng zstd ra file .tar.zst kèm timestamp.
Bước 2: Bổ sung chế độ giải nén phục hồi (restore), tùy chọn mức nén (--level 1..19) và thống kê tốc độ nén (MB/s) cùng tỉ lệ tiết kiệm dung lượng.
Bước 3: Tích hợp chế độ chạy định kỳ (--interval <phút>) kết hợp xoay vòng bản sao lưu (--keep <N>) tự động giữ lại N bản mới nhất và xóa bản cũ.
Project 1: rg-mini — Công cụ tìm kiếm file đa luồng (mini ripgrep).

Bài này sẽ giúp bạn làm chủ 3 trụ cột concurrency của Rust: Thread Pool, Bounded Channel (chống tràn RAM), và Ownership khi truyền dữ liệu giữa các luồng.

1. Kiến trúc hệ thống (Producer - Consumer)
Thay vì tạo 1 thread cho mỗi file (sẽ nổ RAM nếu gặp 100.000 file), ta dùng mô hình Worker Pool:

Producer (1 thread): Quét thư mục, đẩy đường dẫn file vào job_channel (giới hạn kích thước để tạo backpressure).

Workers (N threads = số nhân CPU): Cùng lắng nghe job_channel, lấy file ra đọc từng dòng bằng BufReader (không load cả file vào RAM), tìm từ khóa rồi bắn kết quả vào result_channel.

Collector (Main thread): Nhận kết quả từ result_channel và in ra màn hình theo thời gian thực.

# ---
cargo new rg-mini
cd rg-mini


cargo run --release -- "fn main" .

# ---














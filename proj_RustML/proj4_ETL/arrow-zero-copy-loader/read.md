Sang Project 2 của Nhóm 4 (Xử lý Dữ liệu & Feature Engineering): arrow-zero-copy-loader (arrow + parquet) — tự xây dựng DataLoader đọc từng batch trực tiếp từ định dạng Apache Arrow/Parquet theo cơ chế Zero-Copy để nạp vào mô hình ML mà không tốn RAM copy từng dòng.

Trước khi đọc code, bạn chỉ cần nắm 3 ý cốt lõi của Apache Arrow:

RecordBatch là gì?
Là một "khối bảng con" gồm batch_size dòng (vd: 4096 dòng) lưu liên tiếp theo từng cột trong RAM. Thay vì nạp cả tệp Parquet hàng GB vào bộ nhớ cùng lúc, ta chỉ giữ đúng 1 RecordBatch đang xử lý trong RAM rồi giải phóng ngay khi sang batch tiếp theo.
Cơ chế Zero-Copy (arr.values()):
Khi đọc 1 cột Float64Array từ RecordBatch, dữ liệu số thực đã nằm sẵn trong một vùng nhớ phẳng liên tục (Buffer). Gọi arr.values() trả về trực tiếp lát cắt &[f64] trỏ thẳng vào bộ nhớ đó — 0 lần cấp phát Vec mới, 0 byte copy.
Đọc nối tiếp từ Project trước hoặc tự sinh:
Code sẽ ưu tiên đọc thẳng tệp ..\polars-etl-pipeline\train.parquet bạn vừa xuất ở Project 1; nếu không tìm thấy sẽ tự tạo 1 tệp sample_data.parquet (200.000 dòng) bằng ArrowWriter để chạy độc lập ngay lập tức.

Lộ trình 2 bước cho arrow-zero-copy-loader:

Bước 1: Dựng lõi đọc streaming từng RecordBatch bằng ParquetRecordBatchReaderBuilder, ép kiểu cột Arrow sang Float64Array/Int32Array và đọc trực tiếp slice &[f64] theo cơ chế Zero-Copy.
Bước 2: Đóng gói thành struct ArrowDataLoader (triển khai Iterator), bổ sung Projection Pushdown (chỉ giải nén đúng các cột đặc trưng + nhãn cần thiết từ ổ cứng) và đo thông lượng đọc (triệu dòng/giây).
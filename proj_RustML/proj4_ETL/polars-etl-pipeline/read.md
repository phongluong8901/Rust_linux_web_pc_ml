Bắt đầu Nhóm 4 (Xử lý Dữ liệu & Feature Engineering — Dataframes & ETL) với Project 1: polars-etl-pipeline (polars) — xây dựng đường ống xử lý dữ liệu tốc độ cao trên 1 triệu dòng bằng cơ chế Lazy Evaluation của Polars (nhanh gấp nhiều lần Pandas).

Trước khi đọc code, bạn chỉ cần nắm 3 điểm cốt lõi làm nên tốc độ vượt trội của Polars:

Lưu trữ theo cột (Columnar — Apache Arrow):
Thay vì lưu từng dòng rời rạc, Polars lưu toàn bộ giá trị của 1 cột nằm liên tiếp nhau trong RAM. Khi cần tính tổng hay lọc trên cột price, CPU quét thẳng 1 dải bộ nhớ liên tục và tự động dùng lệnh SIMD + đa luồng trên toàn bộ nhân CPU.
Đánh giá lười (Lazy Evaluation với LazyFrame):
Khi bạn viết chuỗi lệnh .filter(...).group_by(...).agg(...), Polars chưa chạy ngay mà ghi lại thành một kế hoạch truy vấn (Logical Plan).
Chỉ khi gọi .collect(), bộ tối ưu hóa (Query Optimizer) mới tự động đẩy bộ lọc xuống sát lúc đọc file (Predicate Pushdown) và chỉ đọc đúng các cột cần dùng (Projection Pushdown) $\rightarrow$ tiết kiệm tối đa RAM và thời gian I/O.
Định dạng Parquet (chuẩn lưu trữ cho Big Data / ML):
Nhỏ hơn CSV từ 5–10 lần nhờ nén theo cột, giữ nguyên kiểu dữ liệu (f64, i64, String) nên đọc lại không tốn bước parse chuỗi như CSV.

Lộ trình 2 bước cho polars-etl-pipeline:

Bước 1: Sinh tệp dữ liệu lớn 1.000.000 dòng lưu dưới dạng Parquet, đọc bằng LazyFrame::scan_parquet, lọc + gom nhóm (group_by + agg), in kế hoạch tối ưu (Optimized Plan) và đo tốc độ xử lý.
Bước 2: Bổ sung Feature Engineering (tạo đặc trưng mới, chuẩn hóa Z-Score, mã hóa phân loại), chia tập Train/Test (80/20) và xuất ra train.parquet & test.parquet.
- Nhóm 4: Xử lý Dữ liệu & Feature Engineering (Dataframes & ETL)
Tiền xử lý hàng triệu dòng dữ liệu trước khi đưa vào mô hình với tốc độ vượt trội Python/Pandas.
polars-etl-pipeline (polars): Đọc/lọc/gom nhóm hàng triệu dòng từ file Parquet/CSV bằng Lazy Evaluation của Polars, tạo đặc trưng (feature engineering) và xuất tập train/test.
arrow-zero-copy-loader (arrow + parquet): Xây dựng DataLoader đọc batch trực tiếp từ định dạng Apache Arrow/Parquet theo cơ chế Zero-Copy để nạp vào mô hình mà không tốn RAM.
streaming-feature-store (tokio + polars): Tính toán đặc trưng cửa sổ trượt (rolling mean, z-score) theo thời gian thực trên luồng dữ liệu đến liên tục.

# ---
cargo new polars-etl-pipeline
cd polars-etl-pipeline

- 
cargo new arrow-zero-copy-loader
cd arrow-zero-copy-loader

- 
cargo new streaming-feature-store
cd streaming-feature-store
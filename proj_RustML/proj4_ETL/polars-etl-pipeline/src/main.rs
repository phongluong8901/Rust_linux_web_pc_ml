// Sang Bước 2 (bước cuối của polars-etl-pipeline): bổ sung Feature Engineering bằng biểu thức song song của Polars, sau đó chia tập Train/Test (80/20) và xuất ra 2 tệp train.parquet & test.parquet sẵn sàng nạp vào mô hình ML.

// Trước khi đọc code, bạn chỉ cần nắm 3 thao tác Feature Engineering phổ biến nhất được thực hiện trong 1 lần quét duy nhất:

// Tạo đặc trưng mới (with_columns): Tính revenue = price * qty, chuẩn hóa Z-Score (x - mean) / std trực tiếp bằng biểu thức cột của Polars.
// Mã hóa biến phân loại & Boolean sang số: Chuyển is_vip (bool $\rightarrow$ 0/1) và tạo cờ One-Hot mẫu is_electronics (when(...).then(1).otherwise(0)).
// Tạo nhãn mục tiêu (label_high_value) & Chia Train/Test Zero-Copy: Dùng df.slice(offset, length) để cắt 80% đầu làm train và 20% sau làm test mà không phải copy từng dòng thủ công, rồi ghi thẳng ra Parquet.

use polars::prelude::*;
use std::fs::File;
use std::path::Path;
use std::time::Instant;

// =========================================================================
// PHẦN 1: SINH DỮ LIỆU GỐC 1 TRIỆU DÒNG (NẾU CHƯA CÓ TỪ BƯỚC 1)
// =========================================================================
fn ensure_raw_parquet(path: &str, n_rows: usize) -> PolarsResult<()> {
    if Path::new(path).exists() {
        return Ok(());
    }

    let categories_pool = ["electronics", "fashion", "home", "books", "sports"];
    let mut tx_ids = Vec::with_capacity(n_rows);
    let mut categories = Vec::with_capacity(n_rows);
    let mut prices = Vec::with_capacity(n_rows);
    let mut qtys = Vec::with_capacity(n_rows);
    let mut is_vips = Vec::with_capacity(n_rows);

    for i in 0..n_rows {
        tx_ids.push(i as i64);
        categories.push(categories_pool[i % categories_pool.len()]);
        prices.push(10.0 + ((i * 37) % 500) as f64 + ((i % 99) as f64) * 0.01);
        qtys.push(((i % 5) + 1) as i64);
        is_vips.push(i % 4 == 0);
    }

    let mut df = df!(
        "tx_id" => tx_ids,
        "category" => categories,
        "price" => prices,
        "qty" => qtys,
        "is_vip" => is_vips
    )?;

    let mut file = File::create(path)?;
    ParquetWriter::new(&mut file).finish(&mut df)?;
    Ok(())
}

// Hàm tiện ích ghi DataFrame ra file Parquet và trả về dung lượng (MB)
fn write_parquet(df: &mut DataFrame, path: &str) -> PolarsResult<f64> {
    let mut file = File::create(path)?;
    ParquetWriter::new(&mut file).finish(df)?;
    let size_mb = file.metadata()?.len() as f64 / (1024.0 * 1024.0);
    Ok(size_mb)
}

fn main() -> PolarsResult<()> {
    let raw_parquet = "transactions_1m.parquet";
    let train_parquet = "train.parquet";
    let test_parquet = "test.parquet";

    ensure_raw_parquet(raw_parquet, 1_000_000)?;

    println!("================ POLARS-ETL-PIPELINE (STEP 2: FEATURE ENGINEERING) ================");
    let t_total = Instant::now();

    // =====================================================================
    // PHẦN 2: [M] ĐƯỜNG ỐNG FEATURE ENGINEERING BẰNG LAZY EVALUATION
    // Mọi phép biến đổi dưới đây đều được Polars gộp lại và chạy song song đa nhân!
    // =====================================================================
    let features_df = LazyFrame::scan_parquet(raw_parquet, ScanArgsParquet::default())?
        // 1. Lọc bỏ các đơn hàng giá trị quá nhỏ (ví dụ nhiễu < 20.0)
        .filter(col("price").gt_eq(lit(20.0)))
        // 2. Tạo cột trung gian `revenue = price * qty`
        .with_column((col("price") * col("qty").cast(DataType::Float64)).alias("revenue"))
        // 3. Tạo đồng thời nhiều đặc trưng số (Feature Engineering) cho mô hình ML:
        .with_columns([
            // Chuẩn hóa Z-Score cho `price`: (x - mean) / std
            ((col("price") - col("price").mean()) / col("price").std(1)).alias("price_zscore"),
            // Chuẩn hóa Z-Score cho `qty`
            ((col("qty").cast(DataType::Float64) - col("qty").mean()) / col("qty").std(1))
                .alias("qty_zscore"),
            // Mã hóa biến Boolean `is_vip` -> số nguyên 0 / 1
            col("is_vip").cast(DataType::Int32).alias("is_vip_num"),
            // Mã hóa One-Hot mẫu cho nhóm hàng "electronics" (1 nếu đúng, 0 nếu khác)
            when(col("category").eq(lit("electronics")))
                .then(lit(1i32))
                .otherwise(lit(0i32))
                .alias("is_electronics"),
            // Tạo nhãn mục tiêu (Target): đơn hàng giá trị cao (revenue > 600.0 -> 1, ngược lại 0)
            col("revenue")
                .gt(lit(600.0))
                .cast(DataType::Int32)
                .alias("label_high_value"),
        ])
        // 4. Chỉ giữ lại đúng các cột số sạch để nạp thẳng vào mô hình ML (bỏ chuỗi `category` & `tx_id`)
        .select([
            col("price_zscore"),
            col("qty_zscore"),
            col("is_vip_num"),
            col("is_electronics"),
            col("revenue"),
            col("label_high_value"),
        ])
        .collect()?;

    let total_rows = features_df.height();
    println!(
        "[ETL] Da xu ly Feature Engineering cho {} dong trong {:.2} ms",
        total_rows,
        t_total.elapsed().as_secs_f64() * 1000.0
    );
    println!("\n--- 5 DONG DAU CUA BANG DAC TRUNG (FEATURES) ---");
    println!("{}", features_df.head(Some(5)));

    // =====================================================================
    // PHẦN 3: [M] CHIA TẬP TRAIN / TEST (80% / 20%) & XUẤT FILE PARQUET
    // `df.slice(offset, len)` cắt lát gần như tức thời nhờ cấu trúc cột Arrow
    // =====================================================================
    let split_idx = (total_rows as f64 * 0.8) as usize;
    let mut train_df = features_df.slice(0, split_idx);
    let mut test_df = features_df.slice(split_idx as i64, total_rows - split_idx);

    let t_write = Instant::now();
    let train_mb = write_parquet(&mut train_df, train_parquet)?;
    let test_mb = write_parquet(&mut test_df, test_parquet)?;

    println!("\n--- XUAT TAP TRAIN / TEST ---");
    println!(
        "  Train: {:>7} dong -> '{}' ({:.2} MB)",
        train_df.height(),
        train_parquet,
        train_mb
    );
    println!(
        "  Test : {:>7} dong -> '{}' ({:.2} MB)",
        test_df.height(),
        test_parquet,
        test_mb
    );
    println!(
        "  Thoi gian ghi Parquet: {:.2} ms",
        t_write.elapsed().as_secs_f64() * 1000.0
    );
    println!("===================================================================================");
    Ok(())
}

// 3. Chạy và kiểm chứng trên PowerShell
// cargo run --release

// Bạn sẽ thấy toàn bộ pipeline Feature Engineering trên gần 1 triệu dòng + xuất 2 tệp train.parquet và test.parquet hoàn tất chỉ trong vài trăm mili-giây.

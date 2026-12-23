use polars::prelude::*; // Nạp sẵn DataFrame, LazyFrame, col, lit, ParquetWriter...
use std::fs::File;
use std::time::Instant;

// =========================================================================
// PHẦN 1: SINH TỆP PARQUET LỚN (1.000.000 DÒNG GIAO DỊCH THƯƠNG MẠI ĐIỆN TỬ)
// Các cột dữ liệu:
//   - tx_id    : mã giao dịch (0..999_999)
//   - category : nhóm hàng ("electronics", "fashion", "home", "books", "sports")
//   - price    : đơn giá (f64)
//   - qty      : số lượng mua (i64, từ 1..5)
//   - is_vip   : khách hàng VIP hay không (bool)
// =========================================================================
fn generate_million_rows_parquet(path: &str, n_rows: usize) -> PolarsResult<()> {
    let t0 = Instant::now();

    let categories_pool = ["electronics", "fashion", "home", "books", "sports"];

    // Cấp phát sẵn dung lượng cho từng cột (lưu theo cột -> cực kỳ thân thiện với RAM)
    let mut tx_ids = Vec::with_capacity(n_rows);
    let mut categories = Vec::with_capacity(n_rows);
    let mut prices = Vec::with_capacity(n_rows);
    let mut qtys = Vec::with_capacity(n_rows);
    let mut is_vips = Vec::with_capacity(n_rows);

    for i in 0..n_rows {
        tx_ids.push(i as i64);
        categories.push(categories_pool[i % categories_pool.len()]);
        // Tạo giá dao động từ 10.0 -> 510.0
        let price = 10.0 + ((i * 37) % 500) as f64 + ((i % 99) as f64) * 0.01;
        prices.push(price);
        qtys.push(((i % 5) + 1) as i64);
        is_vips.push(i % 4 == 0); // 25% là khách hàng VIP
    }

    // Tạo DataFrame từ các cột bằng macro `df!` của Polars
    let mut df = df!(
        "tx_id" => tx_ids,
        "category" => categories,
        "price" => prices,
        "qty" => qtys,
        "is_vip" => is_vips
    )?;

    // Ghi DataFrame ra tệp nhị phân Parquet (tự động nén theo cột)
    let mut file = File::create(path)?;
    ParquetWriter::new(&mut file).finish(&mut df)?;

    let file_size_mb = file.metadata()?.len() as f64 / (1024.0 * 1024.0);
    println!(
        "[GENERATED] Da tao {} dong -> '{}' ({:.2} MB) trong {:.2} ms",
        n_rows,
        path,
        file_size_mb,
        t0.elapsed().as_secs_f64() * 1000.0
    );
    Ok(())
}

fn main() -> PolarsResult<()> {
    let raw_parquet = "transactions_1m.parquet";
    let n_rows = 1_000_000;

    println!("================ POLARS-ETL-PIPELINE (STEP 1) ================");

    // 1. Sinh dữ liệu 1 triệu dòng xuống đĩa dạng Parquet
    generate_million_rows_parquet(raw_parquet, n_rows)?;

    // =====================================================================
    // PHẦN 2: XÂY DỰNG ĐƯỜNG ỐNG LAZY EVALUATION (CHƯA CHẠY NGAY!)
    // Lưu ý:
    //   - `scan_parquet` KHÔNG nạp toàn bộ file vào RAM mà chỉ mở metadata.
    //   - Ta lọc đơn hàng có `price >= 100.0`, tính cột doanh thu `revenue = price * qty`,
    //     rồi gom nhóm theo `category` để thống kê.
    //   - Cột `tx_id` và `is_vip` KHÔNG được dùng -> Optimizer sẽ TỰ ĐỘNG BỎ QUA
    //     không thèm đọc 2 cột đó từ ổ cứng (Projection Pushdown)!
    // =====================================================================
    let lazy_query = LazyFrame::scan_parquet(raw_parquet, ScanArgsParquet::default())?
        .filter(col("price").gt_eq(lit(100.0)))
        .with_column((col("price") * col("qty").cast(DataType::Float64)).alias("revenue"))
        .group_by([col("category")])
        .agg([
            col("revenue").count().alias("order_count"),
            col("revenue").sum().alias("total_revenue"),
            col("revenue").mean().alias("avg_order_value"),
            col("price").max().alias("max_price"),
        ])
        .sort(
            ["total_revenue"],
            SortMultipleOptions::default().with_order_descending(true),
        );

    // In ra kế hoạch truy vấn ĐÃ TỐI ƯU HÓA để thấy Polars đẩy filter & chọn cột thế nào
    println!("\n--- OPTIMIZED QUERY PLAN (QUERY OPTIMIZER) ---");
    println!("{}", lazy_query.explain(true)?);

    // =====================================================================
    // PHẦN 3: THỰC THI SONG SONG TRÊN TOÀN BỘ NHÂN CPU BẰNG `.collect()`
    // =====================================================================
    let t_run = Instant::now();
    let summary_df = lazy_query.collect()?;
    let elapsed_ms = t_run.elapsed().as_secs_f64() * 1000.0;

    println!(
        "--- KET QUA THONG KE 1 TRIEU DONG ({:.2} ms) ---",
        elapsed_ms
    );
    println!("{summary_df}");
    println!("==============================================================");
    Ok(())
}

// 4. Chạy và kiểm chứng trên PowerShell
// # Lần đầu biên dịch Polars mất khoảng 1-2 phút, nhưng lúc chạy 1 triệu dòng chỉ mất vài chục mili-giây!
// cargo run --release

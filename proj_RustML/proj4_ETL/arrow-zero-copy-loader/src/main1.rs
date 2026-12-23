use arrow::array::{Array, Float64Array, Int32Array};
use arrow::datatypes::{DataType, Field, Schema};
use arrow::record_batch::RecordBatch;
use parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder;
use parquet::arrow::ArrowWriter;
use std::error::Error;
use std::fs::File;
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

// =========================================================================
// PHẦN 1: TẠO FILE PARQUET MẪU BẰNG `ArrowWriter` (NẾU CHƯA CÓ TỪ PROJECT 1)
// Ghi 200.000 dòng gồm 3 cột:
//   - price_zscore     (Float64)
//   - qty_zscore       (Float64)
//   - label_high_value (Int32: 0 hoặc 1)
// =========================================================================
fn create_sample_parquet(path: &str, n_rows: usize) -> Result<(), Box<dyn Error>> {
    // 1. Định nghĩa lược đồ (Schema) cho bảng Arrow
    let schema = Arc::new(Schema::new(vec![
        Field::new("price_zscore", DataType::Float64, false),
        Field::new("qty_zscore", DataType::Float64, false),
        Field::new("label_high_value", DataType::Int32, false),
    ]));

    // 2. Tạo dữ liệu theo từng cột (Columnar)
    let mut price_col = Vec::with_capacity(n_rows);
    let mut qty_col = Vec::with_capacity(n_rows);
    let mut label_col = Vec::with_capacity(n_rows);

    for i in 0..n_rows {
        let p = ((i % 200) as f64 - 100.0) / 50.0;
        let q = ((i % 5) as f64 - 2.0) / 1.4;
        price_col.push(p);
        qty_col.push(q);
        label_col.push(if p + q > 0.5 { 1 } else { 0 });
    }

    // 3. Đóng gói các mảng cột thành 1 RecordBatch và ghi xuống đĩa dạng Parquet
    let batch = RecordBatch::try_new(
        schema.clone(),
        vec![
            Arc::new(Float64Array::from(price_col)),
            Arc::new(Float64Array::from(qty_col)),
            Arc::new(Int32Array::from(label_col)),
        ],
    )?;

    let file = File::create(path)?;
    let mut writer = ArrowWriter::try_new(file, schema, None)?;
    writer.write(&batch)?;
    writer.close()?;
    Ok(())
}

fn main() -> Result<(), Box<dyn Error>> {
    // Ưu tiên đọc thẳng file `train.parquet` do `polars-etl-pipeline` tạo ở Project 1
    let polars_train = "../polars-etl-pipeline/train.parquet";
    let fallback_path = "sample_data.parquet";

    let parquet_path = if Path::new(polars_train).exists() {
        polars_train
    } else {
        if !Path::new(fallback_path).exists() {
            println!("[INFO] Tao file Parquet mau 200.000 dong: {fallback_path}");
            create_sample_parquet(fallback_path, 200_000)?;
        }
        fallback_path
    };

    println!("================ ARROW-ZERO-COPY-LOADER (STEP 1) ================");
    println!("Dang mo tep Parquet: {parquet_path}");

    // =====================================================================
    // PHẦN 2: MỞ STREAMING READER VỚI `batch_size = 8192`
    // - File KHÔNG bị nạp hết vào RAM; mỗi lần lặp `for batch in reader` chỉ giải nén
    //   đúng 8.192 dòng vào 1 `RecordBatch` rồi bỏ ngay sau khi tính xong.
    // =====================================================================
    let file = File::open(parquet_path)?;
    let builder = ParquetRecordBatchReaderBuilder::try_new(file)?;

    // In Schema đọc từ phần Footer của tệp Parquet (chưa hề đọc dữ liệu thật!)
    let schema = builder.schema().clone();
    println!("Schema ({} cot):", schema.fields().len());
    for f in schema.fields() {
        println!("  - {:<18} : {:?}", f.name(), f.data_type());
    }

    let batch_size = 8192;
    let reader = builder.with_batch_size(batch_size).build()?;

    let t0 = Instant::now();
    let mut batch_count = 0usize;
    let mut total_rows = 0usize;
    let mut sum_price = 0.0f64;
    let mut positive_labels = 0usize;

    // =====================================================================
    // PHẦN 3: DUYỆT TỪNG BATCH & TRUY CẬP BỘ NHỚ ZERO-COPY (`.values()`)
    // =====================================================================
    for batch_res in reader {
        let batch = batch_res?;
        batch_count += 1;
        total_rows += batch.num_rows();

        // Lấy cột theo tên và downcast về đúng kiểu mảng Arrow (không copy dữ liệu!)
        let price_arr = batch
            .column_by_name("price_zscore")
            .ok_or("Thieu cot price_zscore")?
            .as_any()
            .downcast_ref::<Float64Array>()
            .ok_or("Cot price_zscore khong phai Float64")?;

        let label_arr = batch
            .column_by_name("label_high_value")
            .ok_or("Thieu cot label_high_value")?
            .as_any()
            .downcast_ref::<Int32Array>()
            .ok_or("Cot label_high_value khong phai Int32")?;

        // ZERO-COPY: `.values()` trả về lát cắt `&[f64]` / `&[i32]` trỏ thẳng vào Arrow Buffer!
        let price_slice: &[f64] = price_arr.values();
        let label_slice: &[i32] = label_arr.values();

        // Ở batch đầu tiên, in địa chỉ con trỏ RAM để chứng minh đang đọc trực tiếp từ Buffer
        if batch_count == 1 {
            println!(
                "\n[ZERO-COPY CHECK] Batch #1 ({} dong) | Ptr price_slice = {:p}",
                batch.num_rows(),
                price_slice.as_ptr()
            );
        }

        // Tính toán trực tiếp trên lát cắt phẳng (rất thân thiện với CPU Cache & SIMD)
        sum_price += price_slice.iter().sum::<f64>();
        positive_labels += label_slice.iter().filter(|&&v| v == 1).count();
    }

    let secs = t0.elapsed().as_secs_f64();
    let throughput = (total_rows as f64) / secs;

    println!("-----------------------------------------------------------------");
    println!("Tong so Batch  : {batch_count} (batch_size = {batch_size})");
    println!("Tong so dong   : {total_rows}");
    println!("Mean price_z   : {:.6}", sum_price / total_rows as f64);
    println!(
        "Positive labels: {positive_labels} ({:.2}%)",
        positive_labels as f64 / total_rows as f64 * 100.0
    );
    println!(
        "Thoi gian doc  : {:.2} ms | Thong luong: {:.2} trieu dong/giay",
        secs * 1000.0,
        throughput / 1e6
    );
    println!("=================================================================");
    Ok(())
}

// 4. Chạy và kiểm chứng trên PowerShell
// cargo run --release

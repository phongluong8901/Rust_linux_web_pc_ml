use linfa::prelude::*; // Nạp sẵn các trait cốt lõi: Fit, Predict, ToConfusionMatrix, SingleTargetRegression
use linfa::Dataset;
use linfa_linear::LinearRegression;
use linfa_logistic::LogisticRegression;
use linfa_preprocessing::linear_scaling::LinearScaler;
use ndarray::{Array1, Array2};
use std::error::Error;

// =========================================================================
// PHẦN 1: PIPELINE HỒI QUY TUYẾN TÍNH (LINEAR REGRESSION)
// Bài toán giả lập: Dự đoán giá nhà (y) dựa trên 2 đặc trưng:
//   - Cột 0: Diện tích (m2)
//   - Cột 1: Số phòng ngủ
// Công thức thật ẩn bên dưới: price = 2.5 * area + 15.0 * rooms + 30.0 + nhiễu nhỏ
// =========================================================================
fn run_linear_regression_pipeline() -> Result<(), Box<dyn Error>> {
    let n_samples = 120;
    let mut x_raw = Vec::with_capacity(n_samples * 2);
    let mut y_raw = Vec::with_capacity(n_samples);

    // 1. Tạo dữ liệu dạng bảng có quy luật + nhiễu nhỏ (deterministic)
    for i in 0..n_samples {
        let area = 30.0 + (i as f64) * 1.5; // Diện tích từ 30m2 -> 208.5m2
        let rooms = ((i % 5) + 1) as f64; // Số phòng từ 1 -> 5
        let noise = ((i as f64 * 1.7).sin()) * 3.0; // Nhiễu dao động trong [-3, +3]

        let price = 2.5 * area + 15.0 * rooms + 30.0 + noise;

        x_raw.push(area);
        x_raw.push(rooms);
        y_raw.push(price);
    }

    // Chuyển Vec phẳng thành ma trận X (120 hàng x 2 cột) và vector nhãn y (120 phần tử)
    let records = Array2::from_shape_vec((n_samples, 2), x_raw)?;
    let targets = Array1::from_vec(y_raw);

    // Đóng gói vào Dataset của linfa và chia 80% train / 20% test
    let dataset = Dataset::new(records, targets);
    let (train, test) = dataset.split_with_ratio(0.8);

    // 2. Chuẩn hóa đặc trưng (Standard Scaling: z = (x - mean) / std)
    // QUAN TRỌNG: Chỉ học mean/std trên tập `train` để tránh rò rỉ thông tin từ tập `test`!
    let scaler = LinearScaler::standard().fit(&train)?;
    let train_scaled = scaler.transform(train);
    let test_scaled = scaler.transform(test);

    // 3. Huấn luyện mô hình Hồi quy tuyến tính trên tập train đã chuẩn hóa
    let model = LinearRegression::default().fit(&train_scaled)?;

    // 4. Dự đoán trên tập test và đánh giá sai số
    let preds = model.predict(&test_scaled);
    let r2 = preds.r2(&test_scaled)?; // R^2 càng gần 1.0 thì mô hình khớp dữ liệu càng tốt
    let mse = preds.mean_squared_error(&test_scaled)?;

    println!("================ 1. LINEAR REGRESSION ================");
    println!(
        "So mau train: {} | So mau test: {}",
        train_scaled.nsamples(),
        test_scaled.nsamples()
    );
    println!("He so trong so (sau scale): {:?}", model.params());
    println!("He so chan (intercept)    : {:.4}", model.intercept());
    println!(
        "Danh gia tren tap Test    : MSE = {:.4} | R^2 = {:.6}",
        mse, r2
    );
    println!("======================================================\n");
    Ok(())
}

// =========================================================================
// PHẦN 2: PIPELINE PHÂN LOẠI NHỊ PHÂN (LOGISTIC REGRESSION)
// Bài toán giả lập: Phân loại sinh viên Đậu (1) / Trượt (0) dựa trên:
//   - Cột 0: Số giờ tự học
//   - Cột 1: Điểm chuyên cần
// =========================================================================
fn run_logistic_regression_pipeline() -> Result<(), Box<dyn Error>> {
    let n_samples = 160;
    let mut x_raw = Vec::with_capacity(n_samples * 2);
    let mut y_raw = Vec::with_capacity(n_samples);

    // 1. Tạo dữ liệu phân loại 2 lớp (0 và 1) có ranh giới tuyến tính + chút nhiễu
    for i in 0..n_samples {
        let study_hours = ((i * 7) % 100) as f64 / 10.0; // 0.0 -> 9.9 giờ
        let attendance = ((i * 13) % 100) as f64; // 0 -> 99%
        let noise = ((i as f64 * 2.3).cos()) * 4.0;

        // Điểm tổng hợp > 65 thì nhãn = 1 (Đậu), ngược lại = 0 (Trượt)
        let score = 5.0 * study_hours + 0.5 * attendance + noise;
        let label: usize = if score >= 65.0 { 1 } else { 0 };

        x_raw.push(study_hours);
        x_raw.push(attendance);
        y_raw.push(label);
    }

    let records = Array2::from_shape_vec((n_samples, 2), x_raw)?;
    let targets = Array1::from_vec(y_raw);

    let dataset = Dataset::new(records, targets);
    let (train, test) = dataset.split_with_ratio(0.8);

    // 2. Chuẩn hóa dữ liệu (rất cần thiết cho Logistic Regression vì 2 cột lệch thang đo: 0..10 vs 0..100)
    let scaler = LinearScaler::standard().fit(&train)?;
    let train_scaled = scaler.transform(train);
    let test_scaled = scaler.transform(test);

    // 3. Huấn luyện Logistic Regression (tối đa 100 vòng lặp tối ưu L-BFGS)
    let model = LogisticRegression::default()
        .max_iterations(100)
        .fit(&train_scaled)?;

    // 4. Dự đoán trên tập test và lập Ma trận nhầm lẫn (Confusion Matrix)
    let preds = model.predict(&test_scaled);
    let cm = preds.confusion_matrix(&test_scaled)?;

    println!("=============== 2. LOGISTIC REGRESSION ===============");
    println!(
        "So mau train: {} | So mau test: {}",
        train_scaled.nsamples(),
        test_scaled.nsamples()
    );
    println!("Accuracy : {:.2}%", cm.accuracy() * 100.0);
    println!("Precision: {:.2}%", cm.precision() * 100.0);
    println!("Recall   : {:.2}%", cm.recall() * 100.0);
    println!("Confusion Matrix:\n{cm:?}");
    println!("======================================================");
    Ok(())
}

fn main() -> Result<(), Box<dyn Error>> {
    run_linear_regression_pipeline()?;
    run_logistic_regression_pipeline()?;
    Ok(())
}

// 4. Chạy và kiểm chứng trên PowerShell
// cargo run --release

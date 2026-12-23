// Sang Bước 2 (bước cuối của linfa-tabular-pipeline): bổ sung SVM với nhân phi tuyến RBF (Gaussian Kernel) và đánh giá chéo 5-Fold Cross-Validation (dataset.fold(5)).

// Trước khi đọc code, bạn chỉ cần nắm 3 ý mới của Bước 2:

// Tại sao cần SVM với nhân RBF (gaussian_kernel)?
// Logistic Regression chỉ vẽ được 1 đường thẳng để tách 2 lớp. Nếu dữ liệu phân bố dạng vòng tròn đồng tâm (lớp true nằm ở tâm, lớp false bao quanh bên ngoài), đường thẳng sẽ thất bại hoàn toàn.
// Nhân RBF (Gaussian) tự động chiếu dữ liệu lên không gian nhiều chiều hơn để tách gọn 2 vòng tròn đó.
// Tại sao cần K-Fold Cross-Validation (dataset.fold(5))?
// Chia train/test 1 lần duy nhất (80/20) dễ bị ăn may hoặc xui do cách chọn mẫu ngẫu nhiên.
// 5-Fold CV chia dữ liệu thành 5 phần bằng nhau: lần lượt lấy 4 phần để train, 1 phần còn lại để valid, lặp lại đủ 5 lần rồi lấy Accuracy trung bình — đánh giá khách quan hơn rất nhiều.
// Chuẩn hóa bên trong từng Fold (chống Data Leakage tuyệt đối):
// Ở mỗi vòng lặp Fold, ta tạo một LinearScaler mới, chỉ .fit() trên 4 phần train của riêng Fold đó, rồi mới .transform() sang phần valid.

use linfa::prelude::*;
use linfa::Dataset;
use linfa_linear::LinearRegression;
use linfa_logistic::LogisticRegression;
use linfa_preprocessing::linear_scaling::LinearScaler;
use linfa_svm::Svm; // [M] Thuật toán SVM
use ndarray::{Array1, Array2};
use std::error::Error;

// =========================================================================
// PHẦN 1: PIPELINE HỒI QUY TUYẾN TÍNH (GIỮ NGUYÊN TỪ BƯỚC 1)
// =========================================================================
fn run_linear_regression_pipeline() -> Result<(), Box<dyn Error>> {
    let n_samples = 120;
    let mut x_raw = Vec::with_capacity(n_samples * 2);
    let mut y_raw = Vec::with_capacity(n_samples);

    for i in 0..n_samples {
        let area = 30.0 + (i as f64) * 1.5;
        let rooms = ((i % 5) + 1) as f64;
        let noise = ((i as f64 * 1.7).sin()) * 3.0;
        let price = 2.5 * area + 15.0 * rooms + 30.0 + noise;

        x_raw.push(area);
        x_raw.push(rooms);
        y_raw.push(price);
    }

    let dataset = Dataset::new(
        Array2::from_shape_vec((n_samples, 2), x_raw)?,
        Array1::from_vec(y_raw),
    );
    let (train, test) = dataset.split_with_ratio(0.8);

    let scaler = LinearScaler::standard().fit(&train)?;
    let train_scaled = scaler.transform(train);
    let test_scaled = scaler.transform(test);

    let model = LinearRegression::default().fit(&train_scaled)?;
    let preds = model.predict(&test_scaled);

    println!("================ 1. LINEAR REGRESSION ================");
    println!(
        "Test MSE = {:.4} | R^2 = {:.6}",
        preds.mean_squared_error(&test_scaled)?,
        preds.r2(&test_scaled)?
    );
    println!("======================================================\n");
    Ok(())
}

// =========================================================================
// PHẦN 2: PIPELINE PHÂN LOẠI NHỊ PHÂN - LOGISTIC REGRESSION (GIỮ NGUYÊN)
// =========================================================================
fn run_logistic_regression_pipeline() -> Result<(), Box<dyn Error>> {
    let n_samples = 160;
    let mut x_raw = Vec::with_capacity(n_samples * 2);
    let mut y_raw = Vec::with_capacity(n_samples);

    for i in 0..n_samples {
        let study_hours = ((i * 7) % 100) as f64 / 10.0;
        let attendance = ((i * 13) % 100) as f64;
        let noise = ((i as f64 * 2.3).cos()) * 4.0;
        let score = 5.0 * study_hours + 0.5 * attendance + noise;

        x_raw.push(study_hours);
        x_raw.push(attendance);
        y_raw.push(if score >= 65.0 { 1usize } else { 0usize });
    }

    let dataset = Dataset::new(
        Array2::from_shape_vec((n_samples, 2), x_raw)?,
        Array1::from_vec(y_raw),
    );
    let (train, test) = dataset.split_with_ratio(0.8);

    let scaler = LinearScaler::standard().fit(&train)?;
    let train_scaled = scaler.transform(train);
    let test_scaled = scaler.transform(test);

    let model = LogisticRegression::default()
        .max_iterations(100)
        .fit(&train_scaled)?;
    let preds = model.predict(&test_scaled);
    let cm = preds.confusion_matrix(&test_scaled)?;

    println!("=============== 2. LOGISTIC REGRESSION ===============");
    println!(
        "Test Accuracy = {:.2}% | Precision = {:.2}% | Recall = {:.2}%",
        cm.accuracy() * 100.0,
        cm.precision() * 100.0,
        cm.recall() * 100.0
    );
    println!("======================================================\n");
    Ok(())
}

// =========================================================================
// PHẦN 3: [M] SVM (NHÂN PHI TUYẾN RBF) + ĐÁNH GIÁ 5-FOLD CROSS-VALIDATION
// Bài toán: Dữ liệu phi tuyến hình vòng tròn đồng tâm (Concentric Circles)
//   - Các điểm có bán kính r < 1.5 (nằm trong lõi) -> nhãn `true`
//   - Các điểm có bán kính r >= 1.5 (vòng ngoài)   -> nhãn `false`
// Lưu ý: `linfa-svm` phân loại nhị phân sử dụng nhãn kiểu `bool` (`true`/`false`).
// =========================================================================
fn run_svm_kfold_pipeline() -> Result<(), Box<dyn Error>> {
    let n_samples = 200;
    let mut x_raw = Vec::with_capacity(n_samples * 2);
    let mut y_raw = Vec::with_capacity(n_samples);

    // 1. Tạo 200 điểm phân bố đều dạng vòng tròn đồng tâm (xen kẽ lớp trong & lớp ngoài)
    for i in 0..n_samples {
        let angle = (i as f64) * 0.6180339887 * std::f64::consts::TAU; // Góc vàng để rải đều
        let is_inner = i % 2 == 0;
        // Bán kính lớp trong ~ 0.6..1.1, lớp ngoài ~ 2.0..2.6
        let radius = if is_inner {
            0.6 + ((i % 5) as f64) * 0.12
        } else {
            2.0 + ((i % 5) as f64) * 0.14
        };

        let x1 = radius * angle.cos();
        let x2 = radius * angle.sin();
        x_raw.push(x1);
        x_raw.push(x2);
        y_raw.push(is_inner); // true = vòng trong, false = vòng ngoài
    }

    let dataset = Dataset::new(
        Array2::from_shape_vec((n_samples, 2), x_raw)?,
        Array1::from_vec(y_raw),
    );

    let k_folds = 5;
    let mut fold_accuracies = Vec::with_capacity(k_folds);

    println!("======== 3. SVM (RBF KERNEL) + {k_folds}-FOLD CROSS-VALIDATION ========");
    println!("Du lieu: {n_samples} diem phi tuyen dang vong tron dong tam");
    println!("----------------------------------------------------------------");

    // 2. Chia dữ liệu thành 5 phần bằng nhau bằng `dataset.fold(5)`
    // Mỗi vòng lặp tự động trả về cặp (train_view: 80%, valid_view: 20%)
    for (fold_idx, (train_view, valid_view)) in dataset.fold(k_folds).into_iter().enumerate() {
        // Chuyển DatasetView -> Dataset sở hữu dữ liệu để truyền vào LinearScaler
        let train = train_view.to_owned();
        let valid = valid_view.to_owned();

        // Chuẩn hóa ĐỘC LẬP bên trong từng Fold (chỉ fit trên train của Fold hiện tại!)
        let scaler = LinearScaler::standard().fit(&train)?;
        let train_scaled = scaler.transform(train);
        let valid_scaled = scaler.transform(valid);

        // Khởi tạo & huấn luyện SVM với nhân RBF (Gaussian):
        // - `pos_neg_weights(10.0, 10.0)`: hệ số phạt C cho lớp dương và lớp âm
        // - `gaussian_kernel(1.5)`: tham số băng thông (epsilon) của nhân RBF
        let model = Svm::<f64, bool>::params()
            .pos_neg_weights(10.0, 10.0)
            .gaussian_kernel(1.5)
            .fit(&train_scaled)?;

        // Dự đoán trên tập valid của Fold này và tính Accuracy
        let preds = model.predict(&valid_scaled);
        let cm = preds.confusion_matrix(&valid_scaled)?;
        let acc = cm.accuracy() * 100.0;
        fold_accuracies.push(acc);

        println!(
            "  Fold {}/{k_folds} | Train: {} | Valid: {} | Accuracy = {:>6.2}%",
            fold_idx + 1,
            train_scaled.nsamples(),
            valid_scaled.nsamples(),
            acc
        );
    }

    // 3. Tính Accuracy trung bình trên toàn bộ 5 Fold
    let mean_acc: f32 = fold_accuracies.iter().sum::<f32>() / (fold_accuracies.len() as f32);

    println!("----------------------------------------------------------------");
    println!("=> Trung binh {k_folds}-Fold CV Accuracy: {:.2}%", mean_acc);
    println!("================================================================");
    Ok(())
}

fn main() -> Result<(), Box<dyn Error>> {
    run_linear_regression_pipeline()?;
    run_logistic_regression_pipeline()?;
    run_svm_kfold_pipeline()?;
    Ok(())
}

// 3. Chạy và kiểm chứng trên PowerShell
// cargo run --release

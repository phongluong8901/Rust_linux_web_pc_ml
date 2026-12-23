// Sang Bước 2 (bước cuối của anomaly-kmeans-pca & khép lại Nhóm 2 — Classical ML): bổ sung thuật toán DBSCAN (linfa_clustering::Dbscan) để phát hiện bất thường theo mật độ và so sánh trực tiếp Precision / Recall với K-Means.

// Trước khi đọc code, bạn chỉ cần nắm 3 điểm khác biệt cốt lõi giữa DBSCAN và K-Means:

// Không cần đoán trước số cụm $K$: K-Means bắt buộc bạn phải chọn k = 3, còn DBSCAN tự gom cụm dựa trên 2 tham số mật độ: bán kính lân cận tolerance ($\varepsilon$) và số điểm tối thiểu min_points.
// Tự động gắn nhãn nhiễu (None): Điểm nào nằm ở vùng thưa thớt (không đủ min_points láng giềng trong bán kính $\varepsilon$) sẽ tự động nhận nhãn None — chính là điểm Bất thường (Anomaly) mà không cần tự tính khoảng cách hay đặt ngưỡng mean + 2.5*std.
// Điểm mạnh thực tế: DBSCAN bắt rất tốt các cụm hình dạng bất kỳ và không bị các điểm ngoại lai (outlier) kéo lệch tâm cụm như K-Means.

use linfa::prelude::*; // Nạp các trait Fit, Predict, Transformer
use linfa::DatasetBase;
use linfa_clustering::{Dbscan, KMeans}; // [M] Thêm Dbscan
use linfa_reduction::Pca;
use ndarray::Array2;
use std::error::Error;

// =========================================================================
// PHẦN 1: SINH DỮ LIỆU CẢM BIẾN 5 CHIỀU (180 MẪU BÌNH THƯỜNG + 6 MẪU LỖI)
// =========================================================================
fn generate_sensor_data() -> (Array2<f64>, Vec<bool>) {
    let mut rows: Vec<f64> = Vec::new();
    let mut ground_truth: Vec<bool> = Vec::new();
    let jitter = |i: usize, salt: f64| ((i as f64 * 1.37 + salt).sin()) * 1.0;

    // 3 chế độ hoạt động bình thường (Idle, Normal, High Load)
    let modes = [
        [15.0, 25.0, 38.0, 5.0, 10.0],
        [45.0, 50.0, 55.0, 35.0, 25.0],
        [78.0, 75.0, 70.0, 80.0, 45.0],
    ];

    for (mode_idx, base) in modes.iter().enumerate() {
        for i in 0..60 {
            let idx = mode_idx * 60 + i;
            rows.push(base[0] + jitter(idx, 1.0) * 4.0);
            rows.push(base[1] + jitter(idx, 2.0) * 3.5);
            rows.push(base[2] + jitter(idx, 3.0) * 2.5);
            rows.push(base[3] + jitter(idx, 4.0) * 5.0);
            rows.push(base[4] + jitter(idx, 5.0) * 3.0);
            ground_truth.push(false);
        }
    }

    // 6 mẫu bất thường (quá nhiệt, rò rỉ RAM, DDoS, lỗi cảm biến...)
    let anomalies = [
        [99.0, 98.0, 105.0, 150.0, 280.0],
        [12.0, 96.0, 40.0, 4.0, 190.0],
        [85.0, 30.0, 110.0, 10.0, 15.0],
        [20.0, 28.0, 42.0, 240.0, 310.0],
        [95.0, 92.0, 35.0, 2.0, 220.0],
        [5.0, 10.0, 15.0, 190.0, 180.0],
    ];

    for a in &anomalies {
        rows.extend_from_slice(a);
        ground_truth.push(true);
    }

    let n_samples = ground_truth.len();
    let matrix = Array2::from_shape_vec((n_samples, 5), rows).expect("Shape 5 cot hop le");
    (matrix, ground_truth)
}

// =========================================================================
// PHẦN 2: CHUẨN HÓA Z-SCORE (ĐƯA MỌI CỘT VỀ MEAN=0, STD=1)
// =========================================================================
fn standardize(x: &Array2<f64>) -> Array2<f64> {
    let (n_rows, n_cols) = x.dim();
    let mut out = x.clone();

    for c in 0..n_cols {
        let col = x.column(c);
        let mean = col.sum() / (n_rows as f64);
        let var = col.iter().map(|&v| (v - mean).powi(2)).sum::<f64>() / (n_rows as f64);
        let std = var.sqrt().max(1e-9);

        for r in 0..n_rows {
            out[(r, c)] = (x[(r, c)] - mean) / std;
        }
    }
    out
}

// =========================================================================
// PHẦN 3: [M] HÀM CHẤM ĐIỂM CHUNG (PRECISION / RECALL) ĐỂ SO SÁNH 2 THUẬT TOÁN
// - Precision: Trong số các điểm bị báo động, bao nhiêu % là lỗi thật? (càng cao càng ít báo nhầm)
// - Recall   : Trong số 6 lỗi thật, thuật toán bắt được bao nhiêu %? (càng cao càng ít bỏ sót)
// =========================================================================
fn score_predictions(preds: &[bool], truth: &[bool]) -> (usize, usize, usize, f64, f64) {
    let (mut tp, mut fp, mut fn_count) = (0, 0, 0);
    for (&p, &t) in preds.iter().zip(truth.iter()) {
        match (p, t) {
            (true, true) => tp += 1,
            (true, false) => fp += 1,
            (false, true) => fn_count += 1,
            (false, false) => {}
        }
    }
    let precision = if tp + fp > 0 {
        tp as f64 / (tp + fp) as f64 * 100.0
    } else {
        0.0
    };
    let recall = if tp + fn_count > 0 {
        tp as f64 / (tp + fn_count) as f64 * 100.0
    } else {
        0.0
    };
    (tp, fp, fn_count, precision, recall)
}

fn main() -> Result<(), Box<dyn Error>> {
    let (raw_x, ground_truth) = generate_sensor_data();
    let n_samples = raw_x.nrows();

    // 1. Chuẩn hóa Z-Score + Giảm chiều 5D -> 2D bằng PCA
    let scaled_x = standardize(&raw_x);
    let dataset = DatasetBase::from(scaled_x);
    let pca = Pca::params(2).fit(&dataset)?;
    let explained_ratio: f64 = pca.explained_variance_ratio().iter().sum::<f64>() * 100.0;

    let reduced_dataset = pca.predict(dataset);
    // Sao chép ma trận 2D (186 x 2) để dùng chung cho cả K-Means lẫn DBSCAN
    let reduced_x = reduced_dataset.records().to_owned();

    // =====================================================================
    // PHƯƠNG PHÁP 1: K-MEANS (DISTANCE-BASED ANOMALY DETECTION)
    // =====================================================================
    let kmeans = KMeans::params(3)
        .max_n_iterations(200)
        .tolerance(1e-5)
        .fit(&reduced_dataset)?;
    let clustered = kmeans.predict(reduced_dataset);
    let centroids = kmeans.centroids();

    let mut distances = Vec::with_capacity(n_samples);
    for r in 0..n_samples {
        let cluster_id = clustered.targets()[r];
        let dist: f64 = clustered
            .records()
            .row(r)
            .iter()
            .zip(centroids.row(cluster_id).iter())
            .map(|(a, b)| (a - b).powi(2))
            .sum::<f64>()
            .sqrt();
        distances.push(dist);
    }

    let mean_d = distances.iter().sum::<f64>() / (n_samples as f64);
    let std_d =
        (distances.iter().map(|&d| (d - mean_d).powi(2)).sum::<f64>() / (n_samples as f64)).sqrt();
    let km_threshold = mean_d + 2.5 * std_d;
    let km_preds: Vec<bool> = distances.iter().map(|&d| d > km_threshold).collect();

    // =====================================================================
    // PHƯƠNG PHÁP 2: [M] DBSCAN (DENSITY-BASED ANOMALY DETECTION)
    // - `params(5)`     : Cần ít nhất 5 điểm gần nhau mới được tính là 1 cụm hợp lệ
    // - `tolerance(0.8)`: Bán kính lân cận (epsilon) trong không gian PCA 2D
    // - Kết quả trả về `Array1<Option<usize>>`:
    //     + `Some(id)` -> điểm bình thường thuộc cụm `id`
    //     + `None`     -> điểm nhiễu / lạc loài (ANOMALY!)
    // =====================================================================
    let dbscan_labels = Dbscan::params(5).tolerance(0.8).transform(&reduced_x)?;

    // Đếm số cụm mà DBSCAN tự động tìm ra (không cần khai báo trước K=3!)
    let dbscan_clusters = dbscan_labels
        .iter()
        .filter_map(|&opt| opt)
        .max()
        .map(|m| m + 1)
        .unwrap_or(0);

    // Điểm nào có nhãn `None` thì gắn cờ bất thường = true
    let db_preds: Vec<bool> = dbscan_labels.iter().map(|opt| opt.is_none()).collect();

    // =====================================================================
    // IN BÁO CÁO SO SÁNH TRỰC TIẾP K-MEANS VS DBSCAN
    // =====================================================================
    let (km_tp, km_fp, km_fn, km_p, km_r) = score_predictions(&km_preds, &ground_truth);
    let (db_tp, db_fp, db_fn, db_p, db_r) = score_predictions(&db_preds, &ground_truth);

    println!("================ ANOMALY-KMEANS-PCA (STEP 2) ================");
    println!(
        "Du lieu: {} mau (6 loi that) | PCA 5D -> 2D giu lai {:.2}% thong tin",
        n_samples, explained_ratio
    );
    println!(
        "DBSCAN tu dong phat hien duoc {} cum binh thuong.",
        dbscan_clusters
    );
    println!("-------------------------------------------------------------");
    println!("CAC DIEM BAT THUONG DO DBSCAN PHAT HIEN (label == None):");
    for r in 0..n_samples {
        if db_preds[r] {
            let tag = if ground_truth[r] {
                "TRUE ANOMALY"
            } else {
                "FALSE ALARM"
            };
            println!(
                "  [Mau #{:>3}] PC=({:>6.2}, {:>6.2}) | CPU={:>5.1}% RAM={:>5.1}% Temp={:>5.1}C -> {}",
                r,
                reduced_x[(r, 0)],
                reduced_x[(r, 1)],
                raw_x[(r, 0)],
                raw_x[(r, 1)],
                raw_x[(r, 2)],
                tag
            );
        }
    }

    println!("-------------------------------------------------------------");
    println!("SO SANH HIEU QUA (K-MEANS vs DBSCAN):");
    println!(
        "  1. K-Means (K=3, dist > {:.2}) | TP={km_tp} FP={km_fp} FN={km_fn} | Precision={km_p:>5.1}% | Recall={km_r:>5.1}%",
        km_threshold
    );
    println!(
        "  2. DBSCAN  (min=5, eps=0.80)  | TP={db_tp} FP={db_fp} FN={db_fn} | Precision={db_p:>5.1}% | Recall={db_r:>5.1}%"
    );
    println!("=============================================================");
    Ok(())
}

// 3. Chạy và kiểm chứng trên PowerShell
// cargo run --release

// Bạn sẽ thấy DBSCAN tự động tìm ra đúng 3 cụm hoạt động bình thường mà không cần khai báo K = 3, đồng thời bắt gọn các điểm lỗi cảm biến có nhãn None.

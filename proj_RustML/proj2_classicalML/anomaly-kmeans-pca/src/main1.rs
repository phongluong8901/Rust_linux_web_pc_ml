use linfa::prelude::*; // Nạp các trait Fit, Predict
use linfa::DatasetBase;
use linfa_clustering::KMeans;
use linfa_reduction::Pca;
use ndarray::Array2;
use std::error::Error;

// =========================================================================
// PHẦN 1: SINH DỮ LIỆU CẢM BIẾN HỆ THỐNG 5 CHIỀU (CÓ TRỘN SẴN ĐIỂM BẤT THƯỜNG)
// 5 đặc trưng của 1 máy chủ / thiết bị IoT:
//   [0] cpu_pct    (%)
//   [1] ram_pct    (%)
//   [2] temp_c     (độ C)
//   [3] net_mbps   (MB/s)
//   [4] latency_ms (ms)
// Trả về: (Ma trận X kích thước N x 5, mảng nhãn thật `is_true_anomaly` chỉ dùng để chấm điểm)
// =========================================================================
fn generate_sensor_data() -> (Array2<f64>, Vec<bool>) {
    let mut rows: Vec<f64> = Vec::new();
    let mut ground_truth: Vec<bool> = Vec::new();

    // Hàm tạo nhiễu nhỏ có quy luật (deterministic) trong khoảng [-1.0, 1.0]
    let jitter = |i: usize, salt: f64| ((i as f64 * 1.37 + salt).sin()) * 1.0;

    // 1. Tạo 180 mẫu BÌNH THƯỜNG chia đều vào 3 chế độ hoạt động (3 cụm tự nhiên):
    //    - Chế độ 0 (Idle)     : CPU ~15%, RAM ~25%, Temp ~38°C, Net ~5 MB/s,  Lat ~10ms
    //    - Chế độ 1 (Normal)   : CPU ~45%, RAM ~50%, Temp ~55°C, Net ~35 MB/s, Lat ~25ms
    //    - Chế độ 2 (High Load): CPU ~78%, RAM ~75%, Temp ~70°C, Net ~80 MB/s, Lat ~45ms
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
            ground_truth.push(false); // Mẫu bình thường
        }
    }

    // 2. Trộn thêm 6 mẫu BẤT THƯỜNG (quá nhiệt, rò rỉ RAM, nghẽn mạng DDoS, CPU treo...)
    let anomalies = [
        [99.0, 98.0, 105.0, 150.0, 280.0], // Quá tải cực đoan + quá nhiệt
        [12.0, 96.0, 40.0, 4.0, 190.0],    // CPU thấp nhưng RAM đầy 96% (Memory Leak!)
        [85.0, 30.0, 110.0, 10.0, 15.0],   // Quạt hỏng -> nhiệt độ vọt lên 110°C
        [20.0, 28.0, 42.0, 240.0, 310.0],  // Lưu lượng mạng & độ trễ tăng đột biến (DDoS)
        [95.0, 92.0, 35.0, 2.0, 220.0],    // Lỗi cảm biến nhiệt độ kết hợp treo dịch vụ
        [5.0, 10.0, 15.0, 190.0, 180.0], // Trạng thái phi lý (máy gần như nghỉ nhưng mạng quá tải)
    ];

    for a in &anomalies {
        rows.extend_from_slice(a);
        ground_truth.push(true); // Mẫu bất thường thật
    }

    let n_samples = ground_truth.len();
    let matrix = Array2::from_shape_vec((n_samples, 5), rows).expect("Shape 5 cot hop le");
    (matrix, ground_truth)
}

// =========================================================================
// PHẦN 2: CHUẨN HÓA Z-SCORE THỦ CÔNG (ĐƯA MỌI CỘT VỀ MEAN=0, STD=1)
// Lý do BẮT BUỘC chuẩn hóa trước khi chạy PCA và K-Means:
//   - Cột `latency_ms` có thể lên tới 300, trong khi `temp_c` chỉ quanh 40..100.
//   - Nếu không chuẩn hóa, PCA và K-Means sẽ bị cột có giá trị lớn "áp đảo" hoàn toàn!
// =========================================================================
fn standardize(x: &Array2<f64>) -> Array2<f64> {
    let (n_rows, n_cols) = x.dim();
    let mut out = x.clone();

    for c in 0..n_cols {
        let col = x.column(c);
        let mean = col.sum() / (n_rows as f64);
        let var = col.iter().map(|&v| (v - mean).powi(2)).sum::<f64>() / (n_rows as f64);
        let std = var.sqrt().max(1e-9); // Tránh chia cho 0 nếu cột là hằng số

        for r in 0..n_rows {
            out[(r, c)] = (x[(r, c)] - mean) / std;
        }
    }
    out
}

fn main() -> Result<(), Box<dyn Error>> {
    // 1. Tạo dữ liệu cảm biến 5 chiều (180 mẫu bình thường + 6 mẫu bất thường)
    let (raw_x, ground_truth) = generate_sensor_data();
    let n_samples = raw_x.nrows();

    // 2. Chuẩn hóa Z-Score cho cả 5 cột
    let scaled_x = standardize(&raw_x);
    // Đóng gói vào DatasetBase không có nhãn (unsupervised learning)
    let dataset = DatasetBase::from(scaled_x);

    // =====================================================================
    // BƯỚC A: GIẢM CHIỀU TỪ 5D XUỐNG 2D BẰNG PCA (`linfa-reduction`)
    // =====================================================================
    let pca = Pca::params(2).fit(&dataset)?;
    // Tính tổng tỷ lệ phương sai (thông tin) giữ lại được sau khi nén 5D -> 2D
    let explained_ratio: f64 = pca.explained_variance_ratio().iter().sum::<f64>() * 100.0;
    // Chiếu toàn bộ 186 mẫu từ 5 chiều xuống còn 2 chiều (PC1, PC2)
    let reduced_dataset = pca.predict(dataset);

    // =====================================================================
    // BƯỚC B: GOM CỤM K-MEANS (K = 3) TRÊN KHÔNG GIAN 2D ĐÃ NÉN
    // =====================================================================
    let k = 3;
    let kmeans = KMeans::params(k)
        .max_n_iterations(200)
        .tolerance(1e-5)
        .fit(&reduced_dataset)?;

    // Gán nhãn cụm (0, 1 hoặc 2) cho từng điểm dữ liệu
    let clustered = kmeans.predict(reduced_dataset);
    let centroids = kmeans.centroids(); // Ma trận 3 x 2 chứa tọa độ tâm của 3 cụm

    // =====================================================================
    // BƯỚC C: TÍNH KHOẢNG CÁCH EUCLID TỚI TÂM CỤM & PHÁT HIỆN ANOMALY
    // =====================================================================
    let mut distances = Vec::with_capacity(n_samples);
    for r in 0..n_samples {
        let cluster_id = clustered.targets()[r];
        let point = clustered.records().row(r);
        let center = centroids.row(cluster_id);

        // Khoảng cách Euclid trong không gian 2D: sqrt((x1 - c1)^2 + (x2 - c2)^2)
        let dist: f64 = point
            .iter()
            .zip(center.iter())
            .map(|(a, b)| (a - b).powi(2))
            .sum::<f64>()
            .sqrt();
        distances.push(dist);
    }

    // Đặt ngưỡng phát hiện bất thường tự động: threshold = mean(dist) + 2.5 * std(dist)
    let mean_d = distances.iter().sum::<f64>() / (n_samples as f64);
    let std_d =
        (distances.iter().map(|&d| (d - mean_d).powi(2)).sum::<f64>() / (n_samples as f64)).sqrt();
    let threshold = mean_d + 2.5 * std_d;

    println!("================ ANOMALY-KMEANS-PCA (STEP 1) ================");
    println!("Du lieu goc    : {} mau x 5 dac trung cam bien", n_samples);
    println!(
        "PCA (5D -> 2D) : Giu lai {:.2}% tong thong tin (phuong sai)",
        explained_ratio
    );
    println!(
        "K-Means (K={k})  : Dist mean = {:.3} | std = {:.3} | Nguong = {:.3}",
        mean_d, std_d, threshold
    );
    println!("-------------------------------------------------------------");
    println!("CAC DIEM BI GAN CO BAT THUONG (dist > {:.3}):", threshold);

    let mut tp = 0usize; // Đoán đúng là bất thường (True Positive)
    let mut fp = 0usize; // Báo nhầm mẫu bình thường (False Positive)
    let mut fn_count = 0usize; // Bỏ sót mẫu bất thường thật (False Negative)

    for r in 0..n_samples {
        let predicted_anomaly = distances[r] > threshold;
        let actual_anomaly = ground_truth[r];

        match (predicted_anomaly, actual_anomaly) {
            (true, true) => tp += 1,
            (true, false) => fp += 1,
            (false, true) => fn_count += 1,
            (false, false) => {}
        }

        if predicted_anomaly {
            let tag = if actual_anomaly {
                "TRUE ANOMALY"
            } else {
                "FALSE ALARM"
            };
            println!(
                "  [Mau #{:>3}] Cluster={} | Dist={:>6.3} | CPU={:>5.1}% RAM={:>5.1}% Temp={:>5.1}C -> {}",
                r,
                clustered.targets()[r],
                distances[r],
                raw_x[(r, 0)],
                raw_x[(r, 1)],
                raw_x[(r, 2)],
                tag
            );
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

    println!("-------------------------------------------------------------");
    println!(
        "Ket qua K-Means: TP={tp} | FP={fp} | FN={fn_count} => Precision={precision:.1}% | Recall={recall:.1}%"
    );
    println!("=============================================================");
    Ok(())
}

// 4. Chạy và kiểm chứng trên PowerShell
// cargo run --release

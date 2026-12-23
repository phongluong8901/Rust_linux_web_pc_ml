use rayon::prelude::*; // Cung cấp `.into_par_iter()` để duyệt song song trên nhiều nhân CPU
use std::time::Instant;

// =========================================================================
// PHẦN 1: CẤU TRÚC DỮ LIỆU DẠNG BẢNG (DATASET)
// Lưu ma trận đặc trưng X dạng phẳng (Row-Major) để tối ưu CPU Cache:
//   - Mẫu thứ `row`, cột đặc trưng thứ `col` nằm tại `x[row * n_features + col]`
// =========================================================================
pub struct TabularData {
    pub n_samples: usize,
    pub n_features: usize,
    pub x: Vec<f64>,
    pub y: Vec<f64>,
}

impl TabularData {
    #[inline]
    pub fn get_x(&self, row: usize, col: usize) -> f64 {
        self.x[row * self.n_features + col]
    }
}

// =========================================================================
// PHẦN 2: CẤU TRÚC NÚT CỦA CÂY QUYẾT ĐỊNH (DECISION TREE NODE)
// Mỗi nút trong cây chỉ có 1 trong 2 trạng thái:
//   - Leaf (Nút lá): dừng chia, trả về giá trị dự đoán (trung bình của các mẫu tại lá).
//   - Split (Nút nhánh): kiểm tra `x[feature_idx] <= threshold` -> rẽ trái hoặc rẽ phải.
// =========================================================================
#[derive(Debug)]
pub enum TreeNode {
    Leaf {
        value: f64,
    },
    Split {
        feature_idx: usize,
        threshold: f64,
        // Bọc trong Box vì enum đệ quy (TreeNode chứa TreeNode) cần biết kích thước cố định lúc biên dịch
        left: Box<TreeNode>,
        right: Box<TreeNode>,
    },
}

// Lưu kết quả ứng viên tốt nhất khi quét tìm điểm cắt
#[derive(Clone, Copy)]
struct BestSplit {
    feature_idx: usize,
    threshold: f64,
    gain: f64,
}

// =========================================================================
// PHẦN 3: CÂY QUYẾT ĐỊNH HỒI QUY (CART REGRESSION TREE)
// =========================================================================
pub struct DecisionTree {
    root: TreeNode,
    pub max_depth: usize,
    pub min_samples_split: usize,
}

impl DecisionTree {
    // Huấn luyện 1 cây quyết định trên tập dữ liệu `data` với nhãn mục tiêu `targets`
    // (Truyền `targets` tách riêng để ở Bước 2, GBDT có thể truyền vào mảng `residuals`!)
    pub fn fit(
        data: &TabularData,
        targets: &[f64],
        max_depth: usize,
        min_samples_split: usize,
    ) -> Self {
        // Ban đầu nút gốc chứa chỉ số (index) của TẤT CẢ các mẫu: 0, 1, 2, ..., n_samples - 1
        // Mẹo tiết kiệm RAM: ta chỉ truyền danh sách chỉ số `Vec<usize>` thay vì copy dữ liệu thật!
        let all_indices: Vec<usize> = (0..data.n_samples).collect();
        let root = Self::build_node(data, targets, &all_indices, 0, max_depth, min_samples_split);

        Self {
            root,
            max_depth,
            min_samples_split,
        }
    }

    // Hàm đệ quy xây dựng từng nút của cây
    fn build_node(
        data: &TabularData,
        targets: &[f64],
        indices: &[usize],
        depth: usize,
        max_depth: usize,
        min_samples_split: usize,
    ) -> TreeNode {
        let n = indices.len();

        // Giá trị dự đoán nếu biến nút này thành Nút Lá = trung bình cộng của `targets` tại nút
        let total_sum: f64 = indices.iter().map(|&i| targets[i]).sum();
        let mean_val = total_sum / (n as f64);

        // ĐIỀU KIỆN DỪNG (chống Overfitting):
        // 1. Đã chạm độ sâu tối đa `max_depth`
        // 2. Số mẫu còn lại ít hơn ngưỡng `min_samples_split`
        if depth >= max_depth || n < min_samples_split {
            return TreeNode::Leaf { value: mean_val };
        }

        // Tìm điểm cắt (feature_idx, threshold) có độ lợi (Gain) cao nhất SONG SONG bằng Rayon
        let best = Self::find_best_split_parallel(data, targets, indices, total_sum);

        // Nếu không tìm được cách chia nào làm giảm sai số (gain <= 0) -> biến thành Nút Lá
        let Some(split) = best else {
            return TreeNode::Leaf { value: mean_val };
        };

        // Phân loại các chỉ số mẫu sang 2 nhánh Trái và Phải theo ngưỡng `split.threshold`
        let mut left_idx = Vec::with_capacity(n / 2);
        let mut right_idx = Vec::with_capacity(n / 2);

        for &i in indices {
            if data.get_x(i, split.feature_idx) <= split.threshold {
                left_idx.push(i);
            } else {
                right_idx.push(i);
            }
        }

        // Phòng hờ trường hợp tất cả mẫu bị dồn về 1 phía
        if left_idx.is_empty() || right_idx.is_empty() {
            return TreeNode::Leaf { value: mean_val };
        }

        // Đệ quy xây tiếp cây con bên Trái và bên Phải (tăng depth + 1)
        let left_node = Self::build_node(
            data,
            targets,
            &left_idx,
            depth + 1,
            max_depth,
            min_samples_split,
        );
        let right_node = Self::build_node(
            data,
            targets,
            &right_idx,
            depth + 1,
            max_depth,
            min_samples_split,
        );

        TreeNode::Split {
            feature_idx: split.feature_idx,
            threshold: split.threshold,
            left: Box::new(left_node),
            right: Box::new(right_node),
        }
    }

    // =====================================================================
    // TÌM ĐIỂM CẮT TỐT NHẤT SONG SONG TRÊN MỌI CỘT ĐẶC TRƯNG (RAYON)
    // =====================================================================
    fn find_best_split_parallel(
        data: &TabularData,
        targets: &[f64],
        indices: &[usize],
        total_sum: f64,
    ) -> Option<BestSplit> {
        let n = indices.len() as f64;
        // Điểm gốc của nút cha: S_total^2 / N
        let parent_score = (total_sum * total_sum) / n;

        // Dùng Rayon duyệt song song toàn bộ các cột đặc trưng `0..data.n_features`
        (0..data.n_features)
            .into_par_iter()
            .filter_map(|feat| {
                // 1. Gom cặp (giá_trị_đặc_trưng, giá_trị_target) của các mẫu trong nút hiện tại
                let mut pairs: Vec<(f64, f64)> = indices
                    .iter()
                    .map(|&i| (data.get_x(i, feat), targets[i]))
                    .collect();

                // 2. Sắp xếp tăng dần theo giá trị đặc trưng -> tốn O(N log N)
                pairs.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));

                // 3. Quét 1 vòng duy nhất từ trái sang phải để thử MỌI ngưỡng cắt khả dĩ
                let mut left_sum = 0.0f64;
                let mut best_gain = 1e-9; // Yêu cầu gain > 1e-9 để tránh chia vô nghĩa do sai số float
                let mut best_thresh = 0.0f64;
                let mut found = false;

                for i in 0..(pairs.len() - 1) {
                    left_sum += pairs[i].1;

                    // Nếu 2 mẫu liền kề có CÙNG giá trị đặc trưng -> KHÔNG thể đặt ngưỡng cắt ở giữa chúng!
                    if (pairs[i + 1].0 - pairs[i].0).abs() < 1e-12 {
                        continue;
                    }

                    let left_count = (i + 1) as f64;
                    let right_count = n - left_count;
                    let right_sum = total_sum - left_sum;

                    // Công thức Gain (tương đương độ giảm SSE):
                    // Gain = (S_L^2 / N_L) + (S_R^2 / N_R) - (S_total^2 / N)
                    let gain = (left_sum * left_sum) / left_count
                        + (right_sum * right_sum) / right_count
                        - parent_score;

                    if gain > best_gain {
                        best_gain = gain;
                        // Đặt ngưỡng cắt ngay trung điểm giữa 2 mẫu liên tiếp
                        best_thresh = 0.5 * (pairs[i].0 + pairs[i + 1].0);
                        found = true;
                    }
                }

                if found {
                    Some(BestSplit {
                        feature_idx: feat,
                        threshold: best_thresh,
                        gain: best_gain,
                    })
                } else {
                    None
                }
            })
            // Chọn ra ứng viên có `gain` lớn nhất trong tất cả các cột đặc trưng
            .reduce_with(|a, b| if a.gain >= b.gain { a } else { b })
    }

    // Dự đoán cho 1 mẫu dữ liệu `row` bằng cách đi từ gốc xuống tới Nút Lá
    pub fn predict_one(&self, data: &TabularData, row: usize) -> f64 {
        let mut node = &self.root;
        loop {
            match node {
                TreeNode::Leaf { value } => return *value,
                TreeNode::Split {
                    feature_idx,
                    threshold,
                    left,
                    right,
                } => {
                    if data.get_x(row, *feature_idx) <= *threshold {
                        node = left;
                    } else {
                        node = right;
                    }
                }
            }
        }
    }
}

// =========================================================================
// PHẦN 4: SINH DỮ LIỆU PHI TUYẾN & ĐO MSE / R^2
// =========================================================================
fn generate_synthetic_data(n_samples: usize, n_features: usize) -> TabularData {
    let mut x = Vec::with_capacity(n_samples * n_features);
    let mut y = Vec::with_capacity(n_samples);

    for i in 0..n_samples {
        let mut row_vals = vec![0.0; n_features];
        for f in 0..n_features {
            // Tạo giá trị đặc trưng trải đều trong [-3.0, 3.0]
            let v = (((i * 31 + f * 17) % 1000) as f64 / 1000.0) * 6.0 - 3.0;
            row_vals[f] = v;
            x.push(v);
        }

        // Công thức mục tiêu PHI TUYẾN (Hồi quy tuyến tính sẽ bó tay, nhưng Cây quyết định học tốt):
        // y = 3*sin(x0) + 0.8*(x1^2) - 2*x2 + nhiễu nhỏ
        let noise = ((i as f64 * 1.9).sin()) * 0.25;
        let target =
            3.0 * row_vals[0].sin() + 0.8 * row_vals[1].powi(2) - 2.0 * row_vals[2] + noise;
        y.push(target);
    }

    TabularData {
        n_samples,
        n_features,
        x,
        y,
    }
}

fn evaluate(y_true: &[f64], y_pred: &[f64]) -> (f64, f64) {
    let n = y_true.len() as f64;
    let mse: f64 = y_true
        .iter()
        .zip(y_pred.iter())
        .map(|(t, p)| (t - p).powi(2))
        .sum::<f64>()
        / n;

    let mean_y: f64 = y_true.iter().sum::<f64>() / n;
    let ss_tot: f64 = y_true.iter().map(|t| (t - mean_y).powi(2)).sum();
    let ss_res: f64 = y_true
        .iter()
        .zip(y_pred.iter())
        .map(|(t, p)| (t - p).powi(2))
        .sum();
    let r2 = 1.0 - (ss_res / ss_tot);
    (mse, r2)
}

fn main() {
    let n_samples = 20_000;
    let n_features = 8; // 3 cột mang tín hiệu thật + 5 cột nhiễu để thử sức cây chọn đúng cột!
    let data = generate_synthetic_data(n_samples, n_features);

    println!("================ GBDT-FROM-SCRATCH (STEP 1: CART TREE) ================");
    println!("Du lieu: {n_samples} mau x {n_features} dac trung (3 cot tin hieu + 5 cot nhieu)");
    println!("-----------------------------------------------------------------------");

    for max_depth in [3, 6, 9] {
        let t0 = Instant::now();
        let tree = DecisionTree::fit(&data, &data.y, max_depth, 10);
        let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;

        let preds: Vec<f64> = (0..data.n_samples)
            .map(|r| tree.predict_one(&data, r))
            .collect();
        let (mse, r2) = evaluate(&data.y, &preds);

        println!(
            "  Single Tree (max_depth={max_depth}) | Time: {:>7.2} ms | MSE: {:>6.4} | R^2: {:.4}",
            elapsed_ms, mse, r2
        );
    }
    println!("=======================================================================");
}

// 4. Chạy và kiểm chứng trên PowerShell
// cargo run --release

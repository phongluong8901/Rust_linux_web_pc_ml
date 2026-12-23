// Sang Bước 2 (bước cuối của gbdt-from-scratch): ghép các cây quyết định nông từ Bước 1 thành mô hình GBDT (Gradient Boosted Decision Trees — mô phỏng XGBoost thu nhỏ) chạy đa luồng và hỗ trợ đọc dữ liệu trực tiếp từ tệp CSV.

// Trước khi đọc code, bạn chỉ cần nắm 3 bước cốt lõi của thuật toán Gradient Boosting (với hàm mất mát MSE):

// Dự đoán khởi đầu (base_pred): Trước khi trồng bất kỳ cây nào, mô hình đoán đại mọi mẫu đều bằng trung bình cộng của nhãn $\bar{y}$.
// Tính phần dư (Residuals = Negative Gradient): Với mỗi mẫu, tính phần đoán còn thiếu: $r_i = y_i - \hat{y}_i$. Sau đó trồng 1 cây quyết định nông (max_depth = 4) chỉ để học cách dự đoán đúng phần dư $r_i$ này.
// Cộng dồn có kiểm soát (learning_rate): Cập nhật dự đoán mới:
// $$\hat{y}_{\text{mới}} = \hat{y}_{\text{cũ}} + \eta \cdot \text{Tree}_m(x)$$
// Việc nhân thêm hệ số học nhỏ $\eta$ (vd: 0.1, gọi là shrinkage) giúp mỗi cây chỉ sửa một phần nhỏ sai số $\rightarrow$ mô hình hội tụ mượt và ít bị học vẹt (overfitting) hơn hẳn 1 cây sâu đơn lẻ.

use rayon::prelude::*;
use std::env;
use std::error::Error;
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::time::Instant;

// =========================================================================
// PHẦN 1: CẤU TRÚC DỮ LIỆU DẠNG BẢNG + ĐỌC CSV + CHIA TRAIN/TEST
// =========================================================================
pub struct TabularData {
    pub n_samples: usize,
    pub n_features: usize,
    pub x: Vec<f64>, // Mảng phẳng Row-Major: mẫu `r`, cột `c` ở vị trí `r * n_features + c`
    pub y: Vec<f64>, // Nhãn mục tiêu (cột cuối cùng nếu đọc từ CSV)
}

impl TabularData {
    #[inline]
    pub fn get_x(&self, row: usize, col: usize) -> f64 {
        self.x[row * self.n_features + col]
    }

    // [M] Đọc tệp CSV số thực (quy ước: các cột đầu là X, cột cuối cùng là nhãn y)
    // Dùng BufReader đọc từng dòng để xử lý mượt file CSV hàng trăm nghìn dòng mà không tốn RAM
    pub fn from_csv(path: &str, has_header: bool) -> Result<Self, Box<dyn Error>> {
        let file = File::open(path)?;
        let reader = BufReader::new(file);

        let mut x = Vec::new();
        let mut y = Vec::new();
        let mut n_features: Option<usize> = None;

        for (line_idx, line_res) in reader.lines().enumerate() {
            let line = line_res?;
            let trimmed = line.trim();
            if trimmed.is_empty() || (has_header && line_idx == 0) {
                continue;
            }

            let vals: Vec<f64> = trimmed
                .split(',')
                .map(|s| s.trim().parse::<f64>())
                .collect::<Result<Vec<_>, _>>()?;

            if vals.len() < 2 {
                return Err(format!("Dong {} co it hon 2 cot", line_idx + 1).into());
            }

            let feat_count = vals.len() - 1;
            match n_features {
                None => n_features = Some(feat_count),
                Some(expected) if expected != feat_count => {
                    return Err(format!(
                        "Dong {} lech so cot ({feat_count} vs {expected})",
                        line_idx + 1
                    )
                    .into());
                }
                _ => {}
            }

            x.extend_from_slice(&vals[..feat_count]);
            y.push(vals[feat_count]);
        }

        let n_samples = y.len();
        let n_features = n_features.ok_or("File CSV rong")?;
        Ok(Self {
            n_samples,
            n_features,
            x,
            y,
        })
    }

    // [M] Chia dữ liệu thành 2 tập Train và Test theo tỷ lệ (vd: 0.8 = 80% train, 20% test)
    pub fn train_test_split(&self, train_ratio: f64) -> (Self, Self) {
        let split_at = ((self.n_samples as f64) * train_ratio) as usize;
        let split_x = split_at * self.n_features;

        let train = Self {
            n_samples: split_at,
            n_features: self.n_features,
            x: self.x[..split_x].to_vec(),
            y: self.y[..split_at].to_vec(),
        };
        let test = Self {
            n_samples: self.n_samples - split_at,
            n_features: self.n_features,
            x: self.x[split_x..].to_vec(),
            y: self.y[split_at..].to_vec(),
        };
        (train, test)
    }
}

// =========================================================================
// PHẦN 2: CÂY QUYẾT ĐỊNH HỒI QUY (CART TREE) - GIỮ NGUYÊN TỪ BƯỚC 1
// =========================================================================
pub enum TreeNode {
    Leaf {
        value: f64,
    },
    Split {
        feature_idx: usize,
        threshold: f64,
        left: Box<TreeNode>,
        right: Box<TreeNode>,
    },
}

#[derive(Clone, Copy)]
struct BestSplit {
    feature_idx: usize,
    threshold: f64,
    gain: f64,
}

pub struct DecisionTree {
    root: TreeNode,
}

impl DecisionTree {
    pub fn fit(
        data: &TabularData,
        targets: &[f64],
        max_depth: usize,
        min_samples_split: usize,
    ) -> Self {
        let all_indices: Vec<usize> = (0..data.n_samples).collect();
        let root = Self::build_node(data, targets, &all_indices, 0, max_depth, min_samples_split);
        Self { root }
    }

    fn build_node(
        data: &TabularData,
        targets: &[f64],
        indices: &[usize],
        depth: usize,
        max_depth: usize,
        min_samples_split: usize,
    ) -> TreeNode {
        let n = indices.len();
        let total_sum: f64 = indices.iter().map(|&i| targets[i]).sum();
        let mean_val = total_sum / (n as f64);

        if depth >= max_depth || n < min_samples_split {
            return TreeNode::Leaf { value: mean_val };
        }

        let Some(split) = Self::find_best_split_parallel(data, targets, indices, total_sum) else {
            return TreeNode::Leaf { value: mean_val };
        };

        let mut left_idx = Vec::with_capacity(n / 2);
        let mut right_idx = Vec::with_capacity(n / 2);
        for &i in indices {
            if data.get_x(i, split.feature_idx) <= split.threshold {
                left_idx.push(i);
            } else {
                right_idx.push(i);
            }
        }

        if left_idx.is_empty() || right_idx.is_empty() {
            return TreeNode::Leaf { value: mean_val };
        }

        TreeNode::Split {
            feature_idx: split.feature_idx,
            threshold: split.threshold,
            left: Box::new(Self::build_node(
                data,
                targets,
                &left_idx,
                depth + 1,
                max_depth,
                min_samples_split,
            )),
            right: Box::new(Self::build_node(
                data,
                targets,
                &right_idx,
                depth + 1,
                max_depth,
                min_samples_split,
            )),
        }
    }

    fn find_best_split_parallel(
        data: &TabularData,
        targets: &[f64],
        indices: &[usize],
        total_sum: f64,
    ) -> Option<BestSplit> {
        let n = indices.len() as f64;
        let parent_score = (total_sum * total_sum) / n;

        (0..data.n_features)
            .into_par_iter()
            .filter_map(|feat| {
                let mut pairs: Vec<(f64, f64)> = indices
                    .iter()
                    .map(|&i| (data.get_x(i, feat), targets[i]))
                    .collect();
                pairs.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));

                let mut left_sum = 0.0f64;
                let mut best_gain = 1e-9;
                let mut best_thresh = 0.0f64;
                let mut found = false;

                for i in 0..(pairs.len() - 1) {
                    left_sum += pairs[i].1;
                    if (pairs[i + 1].0 - pairs[i].0).abs() < 1e-12 {
                        continue;
                    }

                    let left_count = (i + 1) as f64;
                    let right_count = n - left_count;
                    let right_sum = total_sum - left_sum;
                    let gain = (left_sum * left_sum) / left_count
                        + (right_sum * right_sum) / right_count
                        - parent_score;

                    if gain > best_gain {
                        best_gain = gain;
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
            .reduce_with(|a, b| if a.gain >= b.gain { a } else { b })
    }

    #[inline]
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
// PHẦN 3: [M] MÔ HÌNH GRADIENT BOOSTED DECISION TREES (GBDT / MINI-XGBOOST)
// =========================================================================
pub struct GradientBoostedTrees {
    base_pred: f64,           // Dự đoán ban đầu F_0(x) = trung bình của y_train
    learning_rate: f64,       // Hệ số học (shrinkage), thường từ 0.05 -> 0.2
    trees: Vec<DecisionTree>, // Chuỗi các cây quyết định nông học nối tiếp phần dư
}

impl GradientBoostedTrees {
    pub fn fit(
        train: &TabularData,
        n_estimators: usize, // Số lượng cây cần trồng nối tiếp (vd: 50 hoặc 100)
        learning_rate: f64,  // Tốc độ học (vd: 0.1)
        max_depth: usize,    // Độ sâu mỗi cây con (thường nông: 3..5)
        min_samples_split: usize, // Ngưỡng mẫu tối thiểu để tách nút
    ) -> Self {
        let n = train.n_samples;

        // BƯỚC 1: Khởi tạo dự đoán ban đầu bằng trung bình cộng của nhãn y_train
        let base_pred = train.y.iter().sum::<f64>() / (n as f64);
        let mut current_preds = vec![base_pred; n];
        let mut trees = Vec::with_capacity(n_estimators);

        // BƯỚC 2: Vòng lặp Boosting — mỗi vòng trồng thêm 1 cây để sửa lỗi của các cây trước
        for step in 1..=n_estimators {
            // Tính mảng phần dư (residuals) = -gradient của hàm mất mát MSE = y_true - y_pred
            let residuals: Vec<f64> = (0..n)
                .into_par_iter()
                .map(|i| train.y[i] - current_preds[i])
                .collect();

            // Huấn luyện 1 cây quyết định nông dự đoán đúng mảng `residuals` này
            let tree = DecisionTree::fit(train, &residuals, max_depth, min_samples_split);

            // BƯỚC 3: Cập nhật dự đoán hiện tại song song bằng Rayon:
            // F_m(x) = F_{m-1}(x) + learning_rate * tree_m(x)
            current_preds
                .par_iter_mut()
                .enumerate()
                .for_each(|(row, pred)| {
                    *pred += learning_rate * tree.predict_one(train, row);
                });

            trees.push(tree);

            // In tiến độ giảm lỗi Train MSE mỗi 10 cây để quan sát quá trình hội tụ
            if step % 10 == 0 || step == 1 || step == n_estimators {
                let (mse, r2) = evaluate(&train.y, &current_preds);
                println!(
                    "  [GBDT] Cay {:>3}/{n_estimators} | Train MSE: {:>7.4} | Train R^2: {:.4}",
                    step, mse, r2
                );
            }
        }

        Self {
            base_pred,
            learning_rate,
            trees,
        }
    }

    // Dự đoán cho toàn bộ tập dữ liệu (song song theo từng hàng bằng Rayon)
    pub fn predict_all(&self, data: &TabularData) -> Vec<f64> {
        (0..data.n_samples)
            .into_par_iter()
            .map(|row| {
                // Bắt đầu từ base_pred, rồi cộng dồn đóng góp của từng cây con
                let mut sum = self.base_pred;
                for tree in &self.trees {
                    sum += self.learning_rate * tree.predict_one(data, row);
                }
                sum
            })
            .collect()
    }
}

// =========================================================================
// PHẦN 4: SINH DỮ LIỆU GIẢ LẬP & ĐÁNH GIÁ SO SÁNH SINGLE TREE VS GBDT
// =========================================================================
fn generate_synthetic_data(n_samples: usize, n_features: usize) -> TabularData {
    let mut x = Vec::with_capacity(n_samples * n_features);
    let mut y = Vec::with_capacity(n_samples);

    for i in 0..n_samples {
        let mut row_vals = vec![0.0; n_features];
        for f in 0..n_features {
            let v = (((i * 31 + f * 17) % 1000) as f64 / 1000.0) * 6.0 - 3.0;
            row_vals[f] = v;
            x.push(v);
        }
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
    (mse, 1.0 - ss_res / ss_tot)
}

fn main() -> Result<(), Box<dyn Error>> {
    // Cho phép truyền file CSV từ dòng lệnh: `cargo run --release -- data.csv`
    // Nếu không truyền, tự sinh 20.000 mẫu phi tuyến (8 đặc trưng) để benchmark
    let data = if let Some(csv_path) = env::args().nth(1) {
        println!("Dang doc du lieu tu CSV: {csv_path}");
        TabularData::from_csv(&csv_path, true)?
    } else {
        generate_synthetic_data(20_000, 8)
    };

    // Chia 80% Train / 20% Test để đánh giá khả năng tổng quát hóa (chống học vẹt)
    let (train, test) = data.train_test_split(0.8);

    println!("================ GBDT-FROM-SCRATCH (STEP 2) ================");
    println!(
        "Train: {} mau | Test: {} mau | Features: {}",
        train.n_samples, test.n_samples, train.n_features
    );
    println!("------------------------------------------------------------");

    // 1. ĐỐI CHỨNG: Huấn luyện 1 cây đơn lẻ sâu (max_depth = 8)
    let t0 = Instant::now();
    let single_tree = DecisionTree::fit(&train, &train.y, 8, 10);
    let single_ms = t0.elapsed().as_secs_f64() * 1000.0;
    let single_preds: Vec<f64> = (0..test.n_samples)
        .map(|r| single_tree.predict_one(&test, r))
        .collect();
    let (s_mse, s_r2) = evaluate(&test.y, &single_preds);
    println!(
        "1. Single Tree (depth=8)   | Time: {:>7.1} ms | Test MSE: {:>6.4} | Test R^2: {:.4}\n",
        single_ms, s_mse, s_r2
    );

    // 2. GBDT: Huấn luyện 50 cây nông (depth=4, lr=0.1) học nối tiếp phần dư
    let t1 = Instant::now();
    let gbdt = GradientBoostedTrees::fit(&train, 50, 0.1, 4, 10);
    let gbdt_ms = t1.elapsed().as_secs_f64() * 1000.0;
    let gbdt_preds = gbdt.predict_all(&test);
    let (g_mse, g_r2) = evaluate(&test.y, &gbdt_preds);

    println!("------------------------------------------------------------");
    println!(
        "2. GBDT (50 trees, d=4)    | Time: {:>7.1} ms | Test MSE: {:>6.4} | Test R^2: {:.4}",
        gbdt_ms, g_mse, g_r2
    );
    println!("============================================================");
    Ok(())
}

// 3. Chạy và kiểm chứng trên PowerShell
// # Chạy benchmark so sánh Single Tree vs GBDT trên 20.000 mẫu (80/20 train/test)
// cargo run --release

// Bạn sẽ thấy Test MSE giảm mạnh và Test R^2 của GBDT (50 cây nông) vượt trội so với 1 cây sâu đơn lẻ, trong khi thời gian huấn luyện trên 20.000 mẫu vẫn rất nhanh nhờ rayon.

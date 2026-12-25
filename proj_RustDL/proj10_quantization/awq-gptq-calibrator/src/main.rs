use candle_core::{Device, Result, Tensor};

// ============================================================================
// DỰ ÁN 10.2: AWQ 4-BIT ACTIVATION-AWARE CALIBRATOR & PACKING (CANDLE)
//
// Tại sao lượng tử hóa 4-bit ngây thơ (RTN) làm hỏng LLM, còn AWQ giữ nguyên độ chính xác?
//   - Trong LLM, ~1-2% kênh kích hoạt đầu vào X có giá trị cực lớn (Outlier Channels).
//   - Khi làm tròn trọng số W sang 4-bit (chỉ có 15 mức từ -7..+7), sai số làm tròn
//     Delta_W nhân với kênh X ngoại lai sẽ tạo ra sai số đầu ra khổng lồ!
//
// Ý tưởng thiên tài của AWQ (Lin et al., 2023):
//   - Không cần giữ các kênh quan trọng ở FP16 (gây khó cho phần cứng).
//   - Thay vào đó, tìm vector tỉ lệ `s` cho từng kênh đầu vào sao cho:
//       Y = X @ W^T = (X / s) @ (W * s)^T
//     Khi nhân W với s > 1 ở các kênh ngoại lai TRƯỚC khi lượng tử hóa 4-bit,
//     các trọng số quan trọng chiếm nhiều mức lượng tử hơn -> giảm sai số tương đối!
//   - `s` được chọn bằng công thức s = (mean(|X_calib|))^alpha, với alpha trong [0, 1]
//     được tìm tự động bằng Grid Search trên tập hiệu chuẩn nhỏ (Calibration Set).
// ============================================================================

/// Lưu trữ ma trận trọng số đã nén thực sự xuống 4-bit (2 trọng số INT4 / 1 byte u8)
struct PackedInt4Matrix {
    rows: usize,
    cols: usize,
    group_size: usize,
    packed: Vec<u8>,  // Nibble thấp (4 bit đầu) + Nibble cao (4 bit sau)
    scales: Vec<f32>, // 1 hệ số scale FP32 cho mỗi nhóm `group_size` trọng số
}

impl PackedInt4Matrix {
    /// Lượng tử hóa đối xứng 4-bit theo nhóm (q in [-7, +7], lưu dịch +7 -> [0, 14])
    fn quantize_from_tensor(w: &Tensor, group_size: usize) -> Result<Self> {
        let (rows, cols) = w.dims2()?;
        assert_eq!(cols % group_size, 0, "cols phai chia het cho group_size");
        assert_eq!(
            cols % 2,
            0,
            "cols phai chan de dong goi 2 INT4 vao 1 byte u8"
        );

        let data: Vec<f32> = w.flatten_all()?.to_vec1()?;
        let num_groups_per_row = cols / group_size;

        let mut scales = Vec::with_capacity(rows * num_groups_per_row);
        let mut packed = Vec::with_capacity(rows * cols / 2);

        for r in 0..rows {
            let row = &data[r * cols..(r + 1) * cols];
            for g in 0..num_groups_per_row {
                let grp = &row[g * group_size..(g + 1) * group_size];

                // Tính scale cho từng nhóm: max(|w|) / 7.0
                let max_abs = grp.iter().fold(0.0f32, |acc, &v| acc.max(v.abs()));
                let scale = (max_abs / 7.0).max(1e-8);
                scales.push(scale);

                // Đóng gói từng cặp 2 trọng số 4-bit vào 1 byte u8
                for pair in grp.chunks_exact(2) {
                    let q0 = ((pair[0] / scale).round().clamp(-7.0, 7.0) as i8 + 7) as u8;
                    let q1 = ((pair[1] / scale).round().clamp(-7.0, 7.0) as i8 + 7) as u8;
                    packed.push((q0 & 0x0F) | ((q1 & 0x0F) << 4));
                }
            }
        }

        Ok(Self {
            rows,
            cols,
            group_size,
            packed,
            scales,
        })
    }

    /// Giải nén INT4 -> Tensor FP32 để tính toán (mô phỏng kernel dequantize-on-the-fly)
    fn dequantize_to_tensor(&self, device: &Device) -> Result<Tensor> {
        let num_groups_per_row = self.cols / self.group_size;
        let bytes_per_group = self.group_size / 2;
        let mut out = Vec::with_capacity(self.rows * self.cols);

        for r in 0..self.rows {
            for g in 0..num_groups_per_row {
                let scale = self.scales[r * num_groups_per_row + g];
                let byte_start = (r * num_groups_per_row + g) * bytes_per_group;
                let grp_bytes = &self.packed[byte_start..byte_start + bytes_per_group];

                for &b in grp_bytes {
                    let q0 = ((b & 0x0F) as i8) - 7;
                    let q1 = (((b >> 4) & 0x0F) as i8) - 7;
                    out.push((q0 as f32) * scale);
                    out.push((q1 as f32) * scale);
                }
            }
        }

        Tensor::from_vec(out, (self.rows, self.cols), device)
    }

    /// Tổng dung lượng bộ nhớ thực tế (bytes) gồm cả mảng 4-bit và bảng scales
    fn memory_bytes(&self) -> usize {
        self.packed.len() + self.scales.len() * std::mem::size_of::<f32>()
    }
}

/// Tạo dữ liệu kích hoạt X [N, in_dim] mô phỏng phân phối thực tế của LLM:
/// 95% kênh có biên độ chuẩn ~1.0, nhưng 4 kênh ngoại lai có biên độ cực lớn ~18.0!
fn make_llm_activations(n_samples: usize, in_dim: usize, device: &Device) -> Result<Tensor> {
    let base = Tensor::randn(0f32, 1.0, (n_samples, in_dim), device)?;
    let mut channel_mult = vec![1.0f32; in_dim];

    // Gắn 4 kênh ngoại lai (Outlier Channels) phân bổ rải rác trong các nhóm
    for &idx in &[3usize, 37, 71, 109] {
        if idx < in_dim {
            channel_mult[idx] = 18.0;
        }
    }
    let mult = Tensor::from_vec(channel_mult, (1, in_dim), device)?;
    base.broadcast_mul(&mult)
}

/// Tìm vector scaling tối ưu theo thuật toán AWQ trên tập hiệu chuẩn `x_calib`
fn calibrate_awq(
    w: &Tensor,
    x_calib: &Tensor,
    group_size: usize,
) -> Result<(PackedInt4Matrix, Tensor, f32)> {
    let device = w.device();

    // Đầu ra chuẩn FP32 trên tập hiệu chuẩn: Y_ref = X_calib @ W^T
    let y_ref = x_calib.matmul(&w.t()?)?;

    // 1. Đo độ lớn trung bình của từng kênh kích hoạt: s_x = mean(|X_calib|, dim=0) -> [1, in_dim]
    let act_scale = (x_calib.abs()?.mean(0)?.unsqueeze(0)? + 1e-6)?;

    // 2. Grid Search tìm số mũ `alpha` tối ưu trong [0.0, 1.0] (bước 0.05)
    let mut best_alpha = 0.0f32;
    let mut best_mse = f32::MAX;
    let mut best_scale = Tensor::ones_like(&act_scale)?;
    let mut best_packed = PackedInt4Matrix::quantize_from_tensor(w, group_size)?;

    for step in 0..=20 {
        let alpha = (step as f32) * 0.05;

        // s = act_scale^alpha, chuẩn hóa theo trung bình hình học để giữ ổn định biên độ
        let s_raw = act_scale.powf(alpha as f64)?;
        let mean_s = s_raw.mean_all()?.to_scalar::<f32>()?.max(1e-6);
        let s = (s_raw / (mean_s as f64))?; // [1, in_dim]

        // Nhân trọng số W với s theo từng kênh đầu vào, rồi nén 4-bit
        let w_scaled = w.broadcast_mul(&s)?;
        let packed = PackedInt4Matrix::quantize_from_tensor(&w_scaled, group_size)?;
        let w_q = packed.dequantize_to_tensor(device)?;

        // Khi suy luận: X_scaled = X / s -> Y_hat = (X / s) @ W_q^T
        let x_scaled = x_calib.broadcast_div(&s)?;
        let y_hat = x_scaled.matmul(&w_q.t()?)?;

        let mse = (&y_hat - &y_ref)?.sqr()?.mean_all()?.to_scalar::<f32>()?;
        if mse < best_mse {
            best_mse = mse;
            best_alpha = alpha;
            best_scale = s;
            best_packed = packed;
        }
    }

    Ok((best_packed, best_scale, best_alpha))
}

fn main() -> Result<()> {
    let device = Device::Cpu;
    let (in_dim, out_dim, group_size) = (128usize, 64usize, 32usize);

    // 1. Tạo ma trận trọng số FP32 [out_dim, in_dim], tập hiệu chuẩn (32 mẫu) và tập test (64 mẫu)
    let w_fp32 = Tensor::randn(0f32, 0.25, (out_dim, in_dim), &device)?;
    let x_calib = make_llm_activations(32, in_dim, &device)?;
    let x_test = make_llm_activations(64, in_dim, &device)?;
    let y_test_ref = x_test.matmul(&w_fp32.t()?)?;

    // 2. Phương pháp 1: Naive 4-bit RTN (không dùng dữ liệu hiệu chuẩn)
    let rtn_packed = PackedInt4Matrix::quantize_from_tensor(&w_fp32, group_size)?;
    let w_rtn = rtn_packed.dequantize_to_tensor(&device)?;
    let y_test_rtn = x_test.matmul(&w_rtn.t()?)?;
    let rtn_mse = (&y_test_rtn - &y_test_ref)?
        .sqr()?
        .mean_all()?
        .to_scalar::<f32>()?;

    // 3. Phương pháp 2: AWQ 4-bit Calibrated (nhận biết kênh ngoại lai qua x_calib)
    let (awq_packed, awq_scale, best_alpha) = calibrate_awq(&w_fp32, &x_calib, group_size)?;
    let w_awq = awq_packed.dequantize_to_tensor(&device)?;
    let y_test_awq = x_test.broadcast_div(&awq_scale)?.matmul(&w_awq.t()?)?;
    let awq_mse = (&y_test_awq - &y_test_ref)?
        .sqr()?
        .mean_all()?
        .to_scalar::<f32>()?;

    // 4. Báo cáo kết quả nén và độ chính xác trên tập Test (chưa từng thấy lúc hiệu chuẩn)
    let fp32_bytes = in_dim * out_dim * 4;
    let int4_bytes = awq_packed.memory_bytes();
    let compress_ratio = fp32_bytes as f64 / int4_bytes as f64;
    let error_reduction = rtn_mse / awq_mse.max(1e-9);

    println!("=== SO SANH LUONG TU HOA 4-BIT (in={in_dim}, out={out_dim}, group={group_size}) ===");
    println!("  Best AWQ alpha (Grid Search) : {:.2}", best_alpha);
    println!("  Naive 4-bit RTN Test MSE     : {:.6}", rtn_mse);
    println!("  AWQ   4-bit Calib Test MSE   : {:.6}", awq_mse);
    println!(
        "  -> AWQ giam sai so gap       : {:.2}x so voi RTN!",
        error_reduction
    );
    println!("\n=== THONG KE NEN BO NHO (PACKED 2x INT4 / BYTE) ===");
    println!("  FP32 Weight Matrix           : {} bytes", fp32_bytes);
    println!(
        "  Packed INT4 + Group Scales   : {} bytes (Nen {:.2}x)",
        int4_bytes, compress_ratio
    );

    Ok(())
}

// Bước 3: Chạy kiểm chứng
// Bash

// cargo run --release
// Bạn sẽ thấy ngay sự khác biệt rất rõ: trên cùng 1 định dạng 4-bit nén ~6.4x (tính cả bảng scales, còn riêng trọng số giảm đúng 8.0x), AWQ tìm ra alpha tối ưu và giảm sai số đầu ra trên tập test gấp nhiều lần so với lượng tử hóa 4-bit thông thường (RTN).

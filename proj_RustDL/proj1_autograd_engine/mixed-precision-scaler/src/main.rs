use half::{bf16, f16};

// ============================================================================
// DỰ ÁN 1.2: MIXED PRECISION & DYNAMIC LOSS SCALER (FP16 / BF16)
//
// Tại sao cần Mixed Precision?
//   - FP16 (16-bit) nhẹ hơn FP32 một nửa -> tiết kiệm VRAM và chạy nhanh gấp 2-4x.
//   - Nhưng FP16 chỉ biểu diễn được số nhỏ nhất cỡ ~6e-5 (normal) và ~6e-8 (subnormal).
//   - Trong Deep Learning, gradient thường rất nhỏ (1e-6, 1e-7) -> ép sang FP16 sẽ
//     bị làm tròn thẳng về 0.0 (Underflow) -> mô hình chết đứng, không học được!
//
// Giải pháp chuẩn công nghiệp (NVIDIA AMP / PyTorch GradScaler):
//   1. Master Weights (FP32): Lưu bản gốc trọng số ở FP32 để cộng dồn cập nhật nhỏ.
//   2. Forward & Backward ở FP16: Ép trọng số sang FP16 để tính toán nhanh.
//   3. Dynamic Loss Scaling:
//      - Nhân Loss với hệ số `scale` lớn (vd: 4096) trước khi backward
//        => mọi gradient đều được phóng đại lên `scale` lần -> thoát khỏi vùng underflow.
//      - Trước khi cập nhật trọng số, chia ngược gradient cho `scale` (unscale).
//      - Nếu phát hiện `Inf` hoặc `NaN` (do scale quá lớn gây Overflow):
//        BỎ QUA bước cập nhật đó và giảm `scale` đi một nửa (`backoff_factor = 0.5`).
//      - Nếu nhiều bước liên tiếp không bị tràn: tăng `scale` lên gấp đôi (`growth_factor = 2.0`).
// ============================================================================

struct DynamicGradScaler {
    scale: f32,
    growth_factor: f32,
    backoff_factor: f32,
    growth_interval: usize,
    consecutive_good_steps: usize,
}

impl DynamicGradScaler {
    fn new(init_scale: f32, growth_interval: usize) -> Self {
        Self {
            scale: init_scale,
            growth_factor: 2.0,
            backoff_factor: 0.5,
            growth_interval,
            consecutive_good_steps: 0,
        }
    }

    /// Phóng đại Loss trước khi lan truyền ngược (Backward)
    fn scale_loss(&self, loss: f32) -> f32 {
        loss * self.scale
    }

    /// Chia ngược gradient từ FP16 về FP32 và kiểm tra Overflow (Inf / NaN).
    /// Trả về `Some(unscaled_grads)` nếu hợp lệ, hoặc `None` nếu bị tràn số.
    fn unscale_and_check(&self, grads_f16: &[f16]) -> Option<Vec<f32>> {
        let inv_scale = 1.0 / self.scale;
        let mut unscaled = Vec::with_capacity(grads_f16.len());

        for &g in grads_f16 {
            let g_f32 = g.to_f32();
            // Kiểm tra tràn số ngay khi còn ở dạng scaled hoặc sau khi unscale
            if !g_f32.is_finite() {
                return None;
            }
            let val = g_f32 * inv_scale;
            if !val.is_finite() {
                return None;
            }
            unscaled.push(val);
        }
        Some(unscaled)
    }

    /// Cập nhật Master Weights (FP32) bằng SGD nếu gradient sạch; ngược lại hạ `scale`
    fn step_sgd(&mut self, master_weights: &mut [f32], grads_f16: &[f16], lr: f32) -> bool {
        match self.unscale_and_check(grads_f16) {
            Some(grads_f32) => {
                // Gradient sạch -> cập nhật Master Weights ở FP32
                for (w, g) in master_weights.iter_mut().zip(&grads_f32) {
                    *w -= lr * g;
                }
                self.consecutive_good_steps += 1;

                // Nếu đã chạy ổn định đủ `growth_interval` bước -> tăng scale để giữ độ phân giải tốt nhất
                if self.consecutive_good_steps >= self.growth_interval {
                    self.scale *= self.growth_factor;
                    self.consecutive_good_steps = 0;
                }
                true
            }
            None => {
                // Phát hiện Inf/NaN -> BỎ QUA bước cập nhật này và giảm scale đi 1 nửa!
                self.scale = (self.scale * self.backoff_factor).max(1.0);
                self.consecutive_good_steps = 0;
                false
            }
        }
    }
}

/// Bài toán đồ chơi: học trọng số `w` sao cho `w * x ≈ y_true`
/// Dùng hệ số loss rất nhỏ (`1e-6`) để mô phỏng gradient siêu nhỏ trong mạng sâu.
fn compute_grad_f16(w_f16: f16, x: f32, y_true: f32, loss_scale: f32) -> f16 {
    let x_h = f16::from_f32(x);
    let y_h = f16::from_f32(y_true);

    // Forward ở FP16: pred = w * x
    let pred = w_f16 * x_h;
    let diff = pred - y_h;

    // Đạo hàm của Loss = 0.5 * 1e-6 * (w*x - y)^2 theo w là: 1e-6 * (w*x - y) * x
    // Khi có Loss Scaling: d(scale * Loss)/dw = scale * 1e-6 * diff * x
    let grad_f32 = loss_scale * 1e-6 * diff.to_f32() * x_h.to_f32();
    f16::from_f32(grad_f32)
}

fn main() {
    let x = 0.5_f32;
    let y_true = 1.0_f32; // Mục tiêu: w = y_true / x = 2.0
    let lr = 2e5_f32; // Learning rate lớn bù cho hệ số loss 1e-6

    // ========================================================================
    // THÍ NGHIỆM 1: So sánh hiện tượng Underflow giữa FP32, FP16 và BF16
    // ========================================================================
    println!("=== 1. SO SANH UNDERFLOW (Gradient nho = 3e-8) ===");
    let tiny_grad: f32 = 3e-8;
    println!("  FP32 : {:.10}", tiny_grad);
    println!(
        "  FP16 : {:.10}  <-- BI UNDERFLOW VE 0!",
        f16::from_f32(tiny_grad).to_f32()
    );
    println!(
        "  BF16 : {:.10}  <-- Giu duoc nho 8 bit exponent nhu FP32!",
        bf16::from_f32(tiny_grad).to_f32()
    );
    println!();

    // ========================================================================
    // THÍ NGHIỆM 2: Train thuần FP16 (KHÔNG có Loss Scaling)
    // ========================================================================
    println!("=== 2. TRAIN THUAN FP16 (KHONG SCALER) ===");
    let mut w_naive = f16::from_f32(1.9); // Đã gần 2.0 -> diff nhỏ -> gradient siêu nhỏ
    for step in 1..=10 {
        let g = compute_grad_f16(w_naive, x, y_true, 1.0);
        // Cập nhật trực tiếp bằng FP16
        w_naive = f16::from_f32(w_naive.to_f32() - lr * g.to_f32());
        if step == 1 || step == 10 {
            println!(
                "  Step {:2}: w = {:.6}, grad_f16 = {:.8}",
                step,
                w_naive.to_f32(),
                g.to_f32()
            );
        }
    }
    println!("  -> Ket qua: w bi dong bang / sai lech vi gradient bi lam tron mat do chinh xac!\n");

    // ========================================================================
    // THÍ NGHIỆM 3: Mixed Precision FP16 + Dynamic GradScaler + Master Weights
    // ========================================================================
    println!("=== 3. MIXED PRECISION FP16 + DYNAMIC GRADSCALER ===");
    let mut master_w = vec![1.9_f32]; // Bản gốc lưu ở FP32
    let mut scaler = DynamicGradScaler::new(4096.0, 4);

    for step in 1..=12 {
        // Ép Master Weight sang FP16 để tính Forward/Backward
        let w_f16 = f16::from_f32(master_w[0]);

        // Giả lập 1 cú sốc gradient (Overflow) ở bước 6 để test cơ chế tự hạ scale
        let grad_f16 = if step == 6 {
            f16::INFINITY
        } else {
            let scaled_loss_factor = scaler.scale_loss(1.0);
            compute_grad_f16(w_f16, x, y_true, scaled_loss_factor)
        };

        let applied = scaler.step_sgd(&mut master_w, &[grad_f16], lr);
        println!(
            "  Step {:2}: w_master = {:.6} | scale = {:7.1} | status = {}",
            step,
            master_w[0],
            scaler.scale,
            if applied {
                "UPDATED"
            } else {
                "SKIPPED (Overflow! Backoff scale)"
            }
        );
    }
    println!();

    // ========================================================================
    // THÍ NGHIỆM 4: Mixed Precision BF16 (Không cần Loss Scaling)
    // ========================================================================
    println!("=== 4. MIXED PRECISION BF16 (KHONG CAN SCALER) ===");
    let mut master_w_bf16 = 1.9_f32;
    for step in 1..=12 {
        let w_b = bf16::from_f32(master_w_bf16);
        let diff = w_b.to_f32() * x - y_true;
        let grad_b = bf16::from_f32(1e-6 * diff * x);
        master_w_bf16 -= lr * grad_b.to_f32();
        if step == 1 || step == 12 {
            println!(
                "  Step {:2}: w_master = {:.6}, grad_bf16 = {:.10}",
                step,
                master_w_bf16,
                grad_b.to_f32()
            );
        }
    }
}

// cargo run

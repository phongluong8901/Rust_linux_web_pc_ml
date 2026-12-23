// Sang Bước 2 (bước cuối của custom-optimizer-lab & khép lại Nhóm 3 — Deep Learning Frameworks): bổ sung Cosine Annealing LR Scheduler (kèm Linear Warmup), xuất dữ liệu ra loss_curves.csv, và vẽ biểu đồ hội tụ Loss trực tiếp trên Terminal.

// Trước khi đọc code, bạn chỉ cần nắm 3 ý mới của Bước 2:

// Cosine Annealing LR Scheduler + Warmup hoạt động thế nào?
// Giai đoạn Warmup (step < warmup_steps): Tăng tốc độ học lr tuyến tính từ 0 lên max_lr để tránh làm "nổ" gradient ở những bước đầu khi trọng số còn ngẫu nhiên.
// Giai đoạn Cosine Decay (step >= warmup_steps): Giảm lr mượt mà theo nửa chu kỳ hàm $\cos$ từ max_lr xuống min_lr:
// $$\text{lr}_t = \text{min\_lr} + \frac{1}{2}(\text{max\_lr} - \text{min\_lr})\left(1 + \cos\left(\pi \cdot \frac{t - t_{\text{warmup}}}{T - t_{\text{warmup}}}\right)\right)$$
// Nhờ giảm lr từ từ về cuối, mô hình không bị nhảy qua lại quanh đáy thung lũng mà hạ cánh êm xuống cực tiểu.
// Mở rộng trait CustomOptimizer thêm set_lr(&mut self, lr: f64):
// Giúp CosineScheduler có thể điều chỉnh tốc độ học động cho bất kỳ optimizer nào (SGD, RMSProp, AdamW) trước mỗi bước step().
// Trực quan hóa Loss theo thang Log (log10):
// Vì Loss của hàm Rosenbrock giảm rất sâu (từ 12.5 xuống 0.0001), vẽ theo thang tuyến tính sẽ bị bẹp dí ở cuối. Dùng thang log10(loss) giúp nhìn rõ tốc độ hội tụ của từng thuật toán ngay trên Terminal, đồng thời xuất toàn bộ lịch sử ra loss_curves.csv để vẽ thêm bằng Excel/Python nếu cần.

use candle_core::{Device, Result, Tensor, Var};
use std::f64::consts::PI;
use std::fs::File;
use std::io::Write;

// =========================================================================
// PHẦN 1: [M] COSINE ANNEALING LR SCHEDULER (KÈM LINEAR WARMUP)
// - Từ bước 0 -> warmup_steps: tăng tuyến tính từ min_lr -> max_lr
// - Từ warmup_steps -> total_steps: giảm mượt theo đường cong Cosine về min_lr
// =========================================================================
struct CosineAnnealingLr {
    max_lr: f64,
    min_lr: f64,
    warmup_steps: usize,
    total_steps: usize,
}

impl CosineAnnealingLr {
    fn new(max_lr: f64, min_lr: f64, warmup_steps: usize, total_steps: usize) -> Self {
        Self {
            max_lr,
            min_lr,
            warmup_steps,
            total_steps,
        }
    }

    fn get_lr(&self, step: usize) -> f64 {
        // Giai đoạn 1: Linear Warmup
        if self.warmup_steps > 0 && step < self.warmup_steps {
            let ratio = (step + 1) as f64 / self.warmup_steps as f64;
            return self.min_lr + (self.max_lr - self.min_lr) * ratio;
        }

        // Giai đoạn 2: Cosine Decay
        let decay_steps = self.total_steps.saturating_sub(self.warmup_steps).max(1);
        let progress =
            ((step.saturating_sub(self.warmup_steps)) as f64 / decay_steps as f64).clamp(0.0, 1.0);
        let cosine = 0.5 * (1.0 + (PI * progress).cos());
        self.min_lr + (self.max_lr - self.min_lr) * cosine
    }
}

// =========================================================================
// PHẦN 2: TRAIT CHUNG CHO CÁC BỘ TỐI ƯU HÓA (BỔ SUNG `set_lr`)
// =========================================================================
trait CustomOptimizer {
    fn name(&self) -> &'static str;
    fn set_lr(&mut self, lr: f64); // [M] Cho phép Scheduler cập nhật lr động ở mỗi bước
    fn step(&mut self, loss: &Tensor) -> Result<()>;
}

// --- 2.1. SGD + Momentum ---
struct SgdMomentum {
    vars: Vec<Var>,
    velocities: Vec<Tensor>,
    lr: f64,
    momentum: f64,
}

impl SgdMomentum {
    fn new(vars: Vec<Var>, lr: f64, momentum: f64) -> Result<Self> {
        let mut velocities = Vec::with_capacity(vars.len());
        for v in &vars {
            velocities.push(Tensor::zeros_like(v.as_tensor())?);
        }
        Ok(Self {
            vars,
            velocities,
            lr,
            momentum,
        })
    }
}

impl CustomOptimizer for SgdMomentum {
    fn name(&self) -> &'static str {
        "SGD+Momentum"
    }
    fn set_lr(&mut self, lr: f64) {
        self.lr = lr;
    }
    fn step(&mut self, loss: &Tensor) -> Result<()> {
        let grads = loss.backward()?;
        for (var, vel) in self.vars.iter().zip(self.velocities.iter_mut()) {
            if let Some(grad) = grads.get(var.as_tensor()) {
                let new_vel = ((vel.clone() * self.momentum)? + grad)?;
                let updated = (var.as_tensor() - (&new_vel * self.lr)?)?;
                *vel = new_vel;
                var.set(&updated)?;
            }
        }
        Ok(())
    }
}

// --- 2.2. RMSProp ---
struct RmsProp {
    vars: Vec<Var>,
    sq_avgs: Vec<Tensor>,
    lr: f64,
    alpha: f64,
    eps: f64,
}

impl RmsProp {
    fn new(vars: Vec<Var>, lr: f64, alpha: f64, eps: f64) -> Result<Self> {
        let mut sq_avgs = Vec::with_capacity(vars.len());
        for v in &vars {
            sq_avgs.push(Tensor::zeros_like(v.as_tensor())?);
        }
        Ok(Self {
            vars,
            sq_avgs,
            lr,
            alpha,
            eps,
        })
    }
}

impl CustomOptimizer for RmsProp {
    fn name(&self) -> &'static str {
        "RMSProp"
    }
    fn set_lr(&mut self, lr: f64) {
        self.lr = lr;
    }
    fn step(&mut self, loss: &Tensor) -> Result<()> {
        let grads = loss.backward()?;
        for (var, sq_avg) in self.vars.iter().zip(self.sq_avgs.iter_mut()) {
            if let Some(grad) = grads.get(var.as_tensor()) {
                let new_sq =
                    ((sq_avg.clone() * self.alpha)? + (grad.sqr()? * (1.0 - self.alpha))?)?;
                let denom = (new_sq.sqrt()? + self.eps)?;
                let updated = (var.as_tensor() - ((grad / denom)? * self.lr)?)?;
                *sq_avg = new_sq;
                var.set(&updated)?;
            }
        }
        Ok(())
    }
}

// --- 2.3. Custom AdamW ---
struct CustomAdamW {
    vars: Vec<Var>,
    m: Vec<Tensor>,
    v: Vec<Tensor>,
    lr: f64,
    beta1: f64,
    beta2: f64,
    eps: f64,
    weight_decay: f64,
    t: usize,
}

impl CustomAdamW {
    fn new(vars: Vec<Var>, lr: f64, weight_decay: f64) -> Result<Self> {
        let mut m = Vec::with_capacity(vars.len());
        let mut v = Vec::with_capacity(vars.len());
        for var in &vars {
            m.push(Tensor::zeros_like(var.as_tensor())?);
            v.push(Tensor::zeros_like(var.as_tensor())?);
        }
        Ok(Self {
            vars,
            m,
            v,
            lr,
            beta1: 0.9,
            beta2: 0.999,
            eps: 1e-8,
            weight_decay,
            t: 0,
        })
    }
}

impl CustomOptimizer for CustomAdamW {
    fn name(&self) -> &'static str {
        "AdamW+Cosine"
    }
    fn set_lr(&mut self, lr: f64) {
        self.lr = lr;
    }
    fn step(&mut self, loss: &Tensor) -> Result<()> {
        let grads = loss.backward()?;
        self.t += 1;
        let bias_corr1 = 1.0 - self.beta1.powi(self.t as i32);
        let bias_corr2 = 1.0 - self.beta2.powi(self.t as i32);

        for i in 0..self.vars.len() {
            let var = &self.vars[i];
            if let Some(grad) = grads.get(var.as_tensor()) {
                let new_m = ((self.m[i].clone() * self.beta1)? + (grad * (1.0 - self.beta1))?)?;
                let new_v =
                    ((self.v[i].clone() * self.beta2)? + (grad.sqr()? * (1.0 - self.beta2))?)?;
                let m_hat = (&new_m / bias_corr1)?;
                let v_hat = (&new_v / bias_corr2)?;
                let decayed = (var.as_tensor() * (1.0 - self.lr * self.weight_decay))?;
                let denom = (v_hat.sqrt()? + self.eps)?;
                let updated = (decayed - ((m_hat / denom)? * self.lr)?)?;
                self.m[i] = new_m;
                self.v[i] = new_v;
                var.set(&updated)?;
            }
        }
        Ok(())
    }
}

// =========================================================================
// PHẦN 3: HÀM ROSENBROCK & CHẠY THỬ NGHIỆM GHI LẠI LỊCH SỬ LOSS
// =========================================================================
fn rosenbrock_loss(x: &Var, y: &Var) -> Result<Tensor> {
    let one = Tensor::new(1.0f32, x.device())?;
    let term1 = (&one - x.as_tensor())?.sqr()?;
    let term2 = ((y.as_tensor() - x.as_tensor().sqr()?)?.sqr()? * 100.0)?;
    term1 + term2
}

struct RunHistory {
    name: &'static str,
    losses: Vec<f64>,
    final_xy: (f32, f32),
}

fn run_with_scheduler<O: CustomOptimizer>(
    mut opt: O,
    scheduler: Option<&CosineAnnealingLr>,
    x: &Var,
    y: &Var,
    steps: usize,
) -> Result<RunHistory> {
    let mut losses = Vec::with_capacity(steps);

    for step in 0..steps {
        // Nếu có Cosine Scheduler thì cập nhật LR trước khi chạy bước tối ưu
        if let Some(sched) = scheduler {
            opt.set_lr(sched.get_lr(step));
        }
        let loss = rosenbrock_loss(x, y)?;
        losses.push(loss.to_scalar::<f32>()? as f64);
        opt.step(&loss)?;
    }

    let fx = x.as_tensor().to_scalar::<f32>()?;
    let fy = y.as_tensor().to_scalar::<f32>()?;
    Ok(RunHistory {
        name: opt.name(),
        losses,
        final_xy: (fx, fy),
    })
}

// =========================================================================
// PHẦN 4: [M] XUẤT CSV & VẼ BIỂU ĐỒ HỘI TỤ LOSS TRỰC TIẾP TRÊN TERMINAL
// =========================================================================
fn export_csv(path: &str, runs: &[RunHistory], steps: usize) -> std::io::Result<()> {
    let mut file = File::create(path)?;
    // Dòng tiêu đề: step,SGD+Momentum,RMSProp,AdamW+Cosine
    write!(file, "step")?;
    for r in runs {
        write!(file, ",{}", r.name)?;
    }
    writeln!(file)?;

    for s in 0..steps {
        write!(file, "{s}")?;
        for r in runs {
            write!(file, ",{:.8}", r.losses[s])?;
        }
        writeln!(file)?;
    }
    Ok(())
}

// Vẽ thanh tiến độ hội tụ theo thang log10(loss) tại các mốc bước (0, 100, 200, ..., 600)
fn print_terminal_chart(runs: &[RunHistory], checkpoints: &[usize]) {
    println!("\n--- BIEU DO HOI TU LOSS (THANG LOG10 - CANG NGAN CANG TOT) ---");
    for run in runs {
        println!(
            "\n[{}] -> Cuoi cung: (x={:.3}, y={:.3})",
            run.name, run.final_xy.0, run.final_xy.1
        );
        for &cp in checkpoints {
            let idx = cp.min(run.losses.len() - 1);
            let loss = run.losses[idx].max(1e-8);
            // Ánh xạ log10(loss) từ [-6.0 .. +1.5] sang độ dài thanh [0 .. 36] ký tự
            let log_v = loss.log10().clamp(-6.0, 1.5);
            let bar_len = (((log_v + 6.0) / 7.5) * 36.0).round() as usize;
            let bar = "#".repeat(bar_len);
            println!("  Step {:>3} | {:<36} | {:.6}", cp, bar, loss);
        }
    }
}

fn main() -> Result<()> {
    let device = Device::Cpu;
    let steps = 600;

    // 1. SGD + Momentum (LR cố định 0.001)
    let (x1, y1) = (Var::new(-1.5f32, &device)?, Var::new(2.0f32, &device)?);
    let sgd = SgdMomentum::new(vec![x1.clone(), y1.clone()], 0.001, 0.9)?;
    let h_sgd = run_with_scheduler(sgd, None, &x1, &y1, steps)?;

    // 2. RMSProp (LR cố định 0.02)
    let (x2, y2) = (Var::new(-1.5f32, &device)?, Var::new(2.0f32, &device)?);
    let rms = RmsProp::new(vec![x2.clone(), y2.clone()], 0.02, 0.9, 1e-8)?;
    let h_rms = run_with_scheduler(rms, None, &x2, &y2, steps)?;

    // 3. AdamW + Cosine Annealing LR Scheduler (Warmup 30 bước lên 0.08, rồi hạ mượt về 0.001)
    let (x3, y3) = (Var::new(-1.5f32, &device)?, Var::new(2.0f32, &device)?);
    let adamw = CustomAdamW::new(vec![x3.clone(), y3.clone()], 0.08, 0.0)?;
    let cosine = CosineAnnealingLr::new(0.08, 0.001, 30, steps);
    let h_adamw = run_with_scheduler(adamw, Some(&cosine), &x3, &y3, steps)?;

    let runs = vec![h_sgd, h_rms, h_adamw];

    println!("================ CUSTOM-OPTIMIZER-LAB (STEP 2) ================");
    println!("Cosine LR Schedule: warmup=30 -> max_lr=0.08 -> min_lr=0.001");
    for s in [0, 30, 150, 300, 450, 599] {
        print!("  step {:>3}: {:.4}", s, cosine.get_lr(s));
    }
    println!();

    // Vẽ biểu đồ hội tụ ngay trên Terminal
    print_terminal_chart(&runs, &[0, 50, 150, 300, 450, 599]);

    // Xuất toàn bộ 600 bước ra file CSV
    let csv_path = "loss_curves.csv";
    export_csv(csv_path, &runs, steps).expect("Ghi file loss_curves.csv thanh cong");
    println!("\n---------------------------------------------------------------");
    println!("[SAVED] Da xuat lich su {steps} buoc ra tep: {csv_path}");
    println!("===============================================================");
    Ok(())
}

// 3. Chạy và kiểm chứng trên PowerShell
// cargo run --release

// # Xem nhanh 10 dòng đầu của file CSV vừa xuất
// Get-Content loss_curves.csv -TotalCount 10

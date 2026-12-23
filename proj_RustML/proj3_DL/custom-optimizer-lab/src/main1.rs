use candle_core::{Device, Result, Tensor, Var};

// =========================================================================
// PHẦN 1: TRAIT CHUNG CHO MỌI BỘ TỐI ƯU HÓA TỰ VIẾT
// Mọi optimizer (SGD, RMSProp, AdamW) đều nhận `loss`, chạy `.backward()`,
// rồi tự cập nhật các biến `Var` bên trong theo công thức riêng.
// =========================================================================
trait CustomOptimizer {
    fn name(&self) -> &'static str;
    fn step(&mut self, loss: &Tensor) -> Result<()>;
}

// =========================================================================
// PHẦN 2: BỘ TỐI ƯU 1 - SGD VỚI MOMENTUM (QUÁN TÍNH)
// Công thức cho từng tham số θ với đạo hàm g = d(loss)/dθ:
//   v_t = momentum * v_{t-1} + g
//   θ_t = θ_{t-1} - lr * v_t
// =========================================================================
struct SgdMomentum {
    vars: Vec<Var>,
    velocities: Vec<Tensor>, // Lưu trạng thái vận tốc v_t cho từng biến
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
        "SGD + Momentum"
    }

    fn step(&mut self, loss: &Tensor) -> Result<()> {
        // Lan truyền ngược tính đạo hàm của loss theo tất cả các Var trong đồ thị
        let grads = loss.backward()?;

        for (var, vel) in self.vars.iter().zip(self.velocities.iter_mut()) {
            if let Some(grad) = grads.get(var.as_tensor()) {
                // 1. Cập nhật vận tốc quán tính: v_t = momentum * v_{t-1} + grad
                let new_vel = ((vel.clone() * self.momentum)? + grad)?;
                // 2. Cập nhật tham số: θ_new = θ_old - lr * v_t
                let updated = (var.as_tensor() - (&new_vel * self.lr)?)?;

                *vel = new_vel;
                var.set(&updated)?;
            }
        }
        Ok(())
    }
}

// =========================================================================
// PHẦN 3: BỘ TỐI ƯU 2 - RMSPROP (BƯỚC NHẢY THÍCH NGHI)
// Công thức:
//   s_t = alpha * s_{t-1} + (1 - alpha) * (g^2)
//   θ_t = θ_{t-1} - lr * g / (sqrt(s_t) + eps)
// =========================================================================
struct RmsProp {
    vars: Vec<Var>,
    sq_avgs: Vec<Tensor>, // Lưu trung bình trượt bình phương đạo hàm s_t
    lr: f64,
    alpha: f64, // Hệ số làm mượt (thường 0.99 hoặc 0.9)
    eps: f64,   // Số cực nhỏ (1e-8) tránh chia cho 0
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

    fn step(&mut self, loss: &Tensor) -> Result<()> {
        let grads = loss.backward()?;

        for (var, sq_avg) in self.vars.iter().zip(self.sq_avgs.iter_mut()) {
            if let Some(grad) = grads.get(var.as_tensor()) {
                // 1. Cập nhật trung bình trượt bình phương đạo hàm: s_t = alpha*s + (1-alpha)*g^2
                let grad_sq = grad.sqr()?;
                let new_sq = ((sq_avg.clone() * self.alpha)? + (grad_sq * (1.0 - self.alpha))?)?;

                // 2. Tính mẫu số chuẩn hóa: sqrt(s_t) + eps
                let denom = (new_sq.sqrt()? + self.eps)?;

                // 3. Cập nhật tham số: θ_new = θ_old - lr * (grad / denom)
                let step_delta = ((grad / denom)? * self.lr)?;
                let updated = (var.as_tensor() - step_delta)?;

                *sq_avg = new_sq;
                var.set(&updated)?;
            }
        }
        Ok(())
    }
}

// =========================================================================
// PHẦN 4: BỘ TỐI ƯU 3 - ADAMW (MOMENTUM + RMSPROP + DECOUPLED WEIGHT DECAY)
// Công thức ở bước thứ t (t = 1, 2, 3...):
//   m_t     = beta1 * m_{t-1} + (1 - beta1) * g            (Moment bậc 1 - quán tính)
//   v_t     = beta2 * v_{t-1} + (1 - beta2) * (g^2)        (Moment bậc 2 - thích nghi)
//   m_hat   = m_t / (1 - beta1^t)                          (Hiệu chỉnh sai lệch khởi tạo 0)
//   v_hat   = v_t / (1 - beta2^t)
//   θ_decay = θ_{t-1} * (1 - lr * weight_decay)            (Decoupled Weight Decay của AdamW)
//   θ_t     = θ_decay - lr * m_hat / (sqrt(v_hat) + eps)
// =========================================================================
struct CustomAdamW {
    vars: Vec<Var>,
    m: Vec<Tensor>, // Moment bậc 1
    v: Vec<Tensor>, // Moment bậc 2
    lr: f64,
    beta1: f64,
    beta2: f64,
    eps: f64,
    weight_decay: f64,
    t: usize, // Bộ đếm bước để tính hiệu chỉnh bias (1 - beta^t)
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
        "AdamW (Custom)"
    }

    fn step(&mut self, loss: &Tensor) -> Result<()> {
        let grads = loss.backward()?;
        self.t += 1;

        // Hệ số hiệu chỉnh bias cho bước t: khi t còn nhỏ, m_t và v_t bị kéo về 0 nên cần chia bù
        let bias_corr1 = 1.0 - self.beta1.powi(self.t as i32);
        let bias_corr2 = 1.0 - self.beta2.powi(self.t as i32);

        for i in 0..self.vars.len() {
            let var = &self.vars[i];
            if let Some(grad) = grads.get(var.as_tensor()) {
                // 1. Cập nhật m_t và v_t
                let new_m = ((self.m[i].clone() * self.beta1)? + (grad * (1.0 - self.beta1))?)?;
                let new_v =
                    ((self.v[i].clone() * self.beta2)? + (grad.sqr()? * (1.0 - self.beta2))?)?;

                // 2. Hiệu chỉnh bias: m_hat và v_hat
                let m_hat = (&new_m / bias_corr1)?;
                let v_hat = (&new_v / bias_corr2)?;

                // 3. Áp dụng Decoupled Weight Decay trực tiếp lên trọng số hiện tại
                let decayed = (var.as_tensor() * (1.0 - self.lr * self.weight_decay))?;

                // 4. Bước cập nhật Adam: decayed - lr * m_hat / (sqrt(v_hat) + eps)
                let denom = (v_hat.sqrt()? + self.eps)?;
                let step_delta = ((m_hat / denom)? * self.lr)?;
                let updated = (decayed - step_delta)?;

                self.m[i] = new_m;
                self.v[i] = new_v;
                var.set(&updated)?;
            }
        }
        Ok(())
    }
}

// =========================================================================
// PHẦN 5: BÀI TEST KINH ĐIỂN - HÀM ROSENBROCK 2D
// f(x, y) = (1 - x)^2 + 100 * (y - x^2)^2
// - Xuất phát từ điểm khó: (x = -1.5, y = 2.0) -> f(-1.5, 2.0) = 12.5
// - Mục tiêu cực tiểu toàn cục: (x = 1.0, y = 1.0) -> f(1.0, 1.0) = 0.0
// =========================================================================
fn rosenbrock_loss(x: &Var, y: &Var) -> Result<Tensor> {
    let one = Tensor::new(1.0f32, x.device())?;
    let term1 = (&one - x.as_tensor())?.sqr()?;
    let term2 = ((y.as_tensor() - x.as_tensor().sqr()?)?.sqr()? * 100.0)?;
    term1 + term2
}

fn run_experiment<O: CustomOptimizer>(mut opt: O, x: &Var, y: &Var, steps: usize) -> Result<()> {
    let mut final_loss = 0.0f32;
    for _ in 0..steps {
        let loss = rosenbrock_loss(x, y)?;
        final_loss = loss.to_scalar::<f32>()?;
        opt.step(&loss)?;
    }

    let fx = x.as_tensor().to_scalar::<f32>()?;
    let fy = y.as_tensor().to_scalar::<f32>()?;
    println!(
        "  {:<16} | Sau {:>4} buoc | (x, y) = ({:>6.3}, {:>6.3}) | Loss = {:.6}",
        opt.name(),
        steps,
        fx,
        fy,
        final_loss
    );
    Ok(())
}

fn main() -> Result<()> {
    let device = Device::Cpu;
    let steps = 600;

    println!("================ CUSTOM-OPTIMIZER-LAB (STEP 1) ================");
    println!("Bai test : Ham Rosenbrock f(x,y) = (1-x)^2 + 100*(y-x^2)^2");
    println!("Xuat phat: (x=-1.5, y=2.0) -> Muc tieu: (x=1.0, y=1.0), Loss=0");
    println!("---------------------------------------------------------------");

    // 1. Thử SGD + Momentum (cần lr nhỏ vì dốc 100*(y-x^2)^2 rất dễ nổ gradient!)
    let (x1, y1) = (Var::new(-1.5f32, &device)?, Var::new(2.0f32, &device)?);
    let sgd = SgdMomentum::new(vec![x1.clone(), y1.clone()], 0.001, 0.9)?;
    run_experiment(sgd, &x1, &y1, steps)?;

    // 2. Thử RMSProp
    let (x2, y2) = (Var::new(-1.5f32, &device)?, Var::new(2.0f32, &device)?);
    let rms = RmsProp::new(vec![x2.clone(), y2.clone()], 0.02, 0.9, 1e-8)?;
    run_experiment(rms, &x2, &y2, steps)?;

    // 3. Thử AdamW (tự cài đặt)
    let (x3, y3) = (Var::new(-1.5f32, &device)?, Var::new(2.0f32, &device)?);
    let adamw = CustomAdamW::new(vec![x3.clone(), y3.clone()], 0.05, 0.0)?;
    run_experiment(adamw, &x3, &y3, steps)?;

    println!("===============================================================");
    Ok(())
}

// 4. Chạy và kiểm chứng trên PowerShell
// cargo run --release

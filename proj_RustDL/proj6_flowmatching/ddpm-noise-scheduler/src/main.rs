use candle_core::{DType, Device, Module, Result, Tensor};
use candle_nn::{linear, ops::silu, AdamW, Linear, Optimizer, ParamsAdamW, VarBuilder, VarMap};

// ============================================================================
// DỰ ÁN 6.2: DDPM & DDIM NOISE SCHEDULER (CANDLE)
//
// Cơ chế cốt lõi của Mô hình Khuếch tán (Ho et al., 2020 - DDPM):
//   1. Quá trình thuận (Forward Diffusion - thêm nhiễu 1 bước thẳng tới bước t):
//        x_t = sqrt(alpha_bar_t) * x_0 + sqrt(1 - alpha_bar_t) * eps
//      với eps ~ N(0, I), alpha_t = 1 - beta_t, alpha_bar_t = tích(alpha_1..t).
//
//   2. Huấn luyện (Training):
//      Mạng nơ-ron eps_theta(x_t, t) học cách DỰ ĐOÁN NHIỄU `eps` vừa thêm vào:
//        Loss = MSE(eps_theta(x_t, t), eps)
//
//   3. Quá trình ngược (Reverse Sampling - sinh ảnh từ nhiễu thuần x_T ~ N(0, I)):
//      - DDPM (chậm, đi từng bước t -> t-1, có thêm nhiễu ngẫu nhiên):
//          mean = (1 / sqrt(alpha_t)) * (x_t - ((1 - alpha_t) / sqrt(1 - alpha_bar_t)) * eps_pred)
//          x_{t-1} = mean + sqrt(beta_t) * z
//      - DDIM (Song et al., 2020 - nhanh, nhảy cóc t -> t_prev, tất định eta = 0):
//          x0_pred = (x_t - sqrt(1 - alpha_bar_t) * eps_pred) / sqrt(alpha_bar_t)
//          x_prev  = sqrt(alpha_bar_prev) * x0_pred + sqrt(1 - alpha_bar_prev) * eps_pred
// ============================================================================

struct NoiseScheduler {
    num_steps: usize,
    betas: Vec<f64>,
    alphas: Vec<f64>,
    alpha_bars: Vec<f64>, // Tích lũy alpha_1 * alpha_2 * ... * alpha_t
}

impl NoiseScheduler {
    fn new(num_steps: usize, beta_start: f64, beta_end: f64) -> Self {
        let mut betas = Vec::with_capacity(num_steps);
        let mut alphas = Vec::with_capacity(num_steps);
        let mut alpha_bars = Vec::with_capacity(num_steps);

        let mut bar = 1.0;
        for t in 0..num_steps {
            let frac = t as f64 / (num_steps - 1).max(1) as f64;
            let beta = beta_start + frac * (beta_end - beta_start);
            let alpha = 1.0 - beta;
            bar *= alpha;

            betas.push(beta);
            alphas.push(alpha);
            alpha_bars.push(bar);
        }

        Self {
            num_steps,
            betas,
            alphas,
            alpha_bars,
        }
    }

    /// Forward Diffusion: pha trộn ảnh gốc `x0` với nhiễu `eps` ở bước thời gian `t`
    fn add_noise(&self, x0: &Tensor, eps: &Tensor, t: usize) -> Result<Tensor> {
        let ab = self.alpha_bars[t];
        let c1 = ab.sqrt();
        let c2 = (1.0 - ab).sqrt();
        (x0 * c1)? + (eps * c2)?
    }

    /// 1 bước khử nhiễu DDPM (t -> t - 1)
    fn ddpm_step(&self, x_t: &Tensor, eps_pred: &Tensor, t: usize) -> Result<Tensor> {
        let alpha_t = self.alphas[t];
        let beta_t = self.betas[t];
        let ab_t = self.alpha_bars[t];

        let coeff = (1.0 - alpha_t) / (1.0 - ab_t).sqrt();
        let mean = ((x_t - (eps_pred * coeff)?)? * (1.0 / alpha_t.sqrt()))?;

        if t == 0 {
            Ok(mean)
        } else {
            let z = Tensor::randn(0f32, 1.0, x_t.shape(), x_t.device())?;
            mean + (z * beta_t.sqrt())?
        }
    }

    /// 1 bước khử nhiễu DDIM (t -> t_prev, nhảy cóc nhiều bước, tất định eta = 0)
    fn ddim_step(
        &self,
        x_t: &Tensor,
        eps_pred: &Tensor,
        t: usize,
        t_prev: Option<usize>,
    ) -> Result<Tensor> {
        let ab_t = self.alpha_bars[t];
        let ab_prev = match t_prev {
            Some(tp) => self.alpha_bars[tp],
            None => 1.0, // Bước cuối cùng: sạch nhiễu hoàn toàn (alpha_bar = 1.0)
        };

        // 1. Ước lượng ảnh gốc x0 từ x_t và eps_pred, kẹp trong [-1, 1] để ổn định
        let x0_pred = ((x_t - (eps_pred * (1.0 - ab_t).sqrt())?)? * (1.0 / ab_t.sqrt()))?
            .clamp(-1.0f32, 1.0f32)?;

        // 2. Chiếu lại về mức nhiễu của bước `t_prev`
        let dir_xt = (eps_pred * (1.0 - ab_prev).sqrt())?;
        (x0_pred * ab_prev.sqrt())? + dir_xt
    }
}

/// Tạo Sinusoidal Timestep Embedding cỡ [batch, dim] cho bước thời gian `t`
fn timestep_embedding(t: usize, batch: usize, dim: usize, device: &Device) -> Result<Tensor> {
    let half = dim / 2;
    let mut emb = Vec::with_capacity(dim);
    for i in 0..half {
        let freq = 10000.0f32.powf(-(i as f32) / (half as f32));
        let angle = (t as f32) * freq;
        emb.push(angle.sin());
    }
    for i in 0..half {
        let freq = 10000.0f32.powf(-(i as f32) / (half as f32));
        let angle = (t as f32) * freq;
        emb.push(angle.cos());
    }
    Tensor::from_vec(emb, (1, dim), device)?.broadcast_as((batch, dim))
}

/// Mạng dự đoán nhiễu eps_theta(x_t, t): nhận ảnh phẳng [B, 64] + t_emb [B, 16] -> [B, 64]
struct DenoiseNet {
    t_dim: usize,
    fc1: Linear,
    fc2: Linear,
    fc3: Linear,
}

impl DenoiseNet {
    fn new(img_dim: usize, t_dim: usize, hidden_dim: usize, vb: VarBuilder) -> Result<Self> {
        Ok(Self {
            t_dim,
            fc1: linear(img_dim + t_dim, hidden_dim, vb.pp("fc1"))?,
            fc2: linear(hidden_dim, hidden_dim, vb.pp("fc2"))?,
            fc3: linear(hidden_dim, img_dim, vb.pp("fc3"))?,
        })
    }

    fn forward(&self, x_t: &Tensor, t: usize) -> Result<Tensor> {
        let (b, _) = x_t.dims2()?;
        let t_emb = timestep_embedding(t, b, self.t_dim, x_t.device())?;
        let inp = Tensor::cat(&[x_t, &t_emb], 1)?;

        let h = silu(&self.fc1.forward(&inp)?)?;
        let h = silu(&self.fc2.forward(&h)?)?;
        self.fc3.forward(&h)
    }
}

/// Tạo ảnh dấu cộng 8x8 chuẩn hóa trong [-1.0, 1.0] (chuẩn đầu vào Diffusion)
fn make_plus_image(batch: usize, device: &Device) -> Result<Tensor> {
    let mut single = Vec::with_capacity(64);
    for r in 0..8 {
        for c in 0..8 {
            let on = (r == 3 || r == 4) || (c == 3 || c == 4);
            single.push(if on { 1.0f32 } else { -1.0f32 });
        }
    }
    Tensor::from_vec(single, (1, 64), device)?
        .broadcast_as((batch, 64))?
        .contiguous()
}

/// In ảnh 8x8 (giá trị trong [-1, 1]) ra terminal bằng ASCII Art
fn print_ascii_8x8(title: &str, pixels: &[f32]) {
    println!("  {}", title);
    for r in 0..8 {
        print!("    ");
        for c in 0..8 {
            // Đưa từ [-1, 1] về [0, 1] để hiển thị
            let v = (pixels[r * 8 + c] + 1.0) * 0.5;
            let ch = if v > 0.65 {
                "##"
            } else if v > 0.35 {
                "++"
            } else if v > 0.15 {
                ".."
            } else {
                "  "
            };
            print!("{ch}");
        }
        println!();
    }
}

fn main() -> Result<()> {
    let device = Device::Cpu;
    let (num_steps, batch_size) = (50, 16);

    let scheduler = NoiseScheduler::new(num_steps, 1e-4, 0.08);
    let x0_batch = make_plus_image(batch_size, &device)?;

    let varmap = VarMap::new();
    let vb = VarBuilder::from_varmap(&varmap, DType::F32, &device);
    let model = DenoiseNet::new(64, 16, 128, vb.pp("denoise"))?;

    let mut opt = AdamW::new(
        varmap.all_vars(),
        ParamsAdamW {
            lr: 0.005,
            ..Default::default()
        },
    )?;

    // ========================================================================
    // 1. HUẤN LUYỆN MÔ HÌNH DỰ ĐOÁN NHIỄU (DDPM TRAINING)
    // ========================================================================
    println!("=== 1. TRAIN DDPM DENOISE NET (T={num_steps} buoc) ===");
    for step in 1..=600 {
        // Chọn bước thời gian t phủ đều từ 0..num_steps
        let t = (step * 17) % num_steps;
        let eps = Tensor::randn(0f32, 1.0, (batch_size, 64), &device)?;

        // Forward diffusion: làm nhiễu ảnh gốc tới bước t
        let x_t = scheduler.add_noise(&x0_batch, &eps, t)?;

        // Mạng dự đoán lại đúng nhiễu `eps` vừa thêm
        let eps_pred = model.forward(&x_t, t)?;
        let loss = (eps_pred - &eps)?.sqr()?.mean_all()?;
        opt.backward_step(&loss)?;

        if step == 1 || step % 200 == 0 {
            println!(
                "  Step {:3}: noise_MSE = {:.5}",
                step,
                loss.to_scalar::<f32>()?
            );
        }
    }

    // ========================================================================
    // 2. SINH ẢNH TỪ NHIỄU THUẦN BẰNG DDPM (50 BƯỚC)
    // ========================================================================
    println!("\n=== 2. SINH ANH TU NHIEU GAUSSIAN BANG DDPM (50 BUOC) ===");
    let init_noise = Tensor::randn(0f32, 1.0, (1, 64), &device)?;
    let mut x_ddpm = init_noise.clone();

    for t in (0..num_steps).rev() {
        let eps_pred = model.forward(&x_ddpm, t)?;
        x_ddpm = scheduler.ddpm_step(&x_ddpm, &eps_pred, t)?;
    }
    let ddpm_vec: Vec<f32> = x_ddpm.flatten_all()?.to_vec1()?;
    print_ascii_8x8("Ket qua DDPM (50 buoc):", &ddpm_vec);

    // ========================================================================
    // 3. SINH ẢNH TỪ CÙNG NHIỄU ĐÓ BẰNG DDIM (CHỈ 10 BƯỚC — NHANH GẤP 5x)
    // ========================================================================
    println!("\n=== 3. SINH ANH BANG DDIM (10 BUOC NHAY COC — NHANH GAP 5x) ===");
    let ddim_steps: Vec<usize> = (0..10).map(|i| i * (num_steps / 10)).rev().collect(); // [45, 40, ..., 5, 0]
    let mut x_ddim = init_noise;

    for i in 0..ddim_steps.len() {
        let t = ddim_steps[i];
        let t_prev = if i + 1 < ddim_steps.len() {
            Some(ddim_steps[i + 1])
        } else {
            None
        };
        let eps_pred = model.forward(&x_ddim, t)?;
        x_ddim = scheduler.ddim_step(&x_ddim, &eps_pred, t, t_prev)?;
    }
    let ddim_vec: Vec<f32> = x_ddim.flatten_all()?.to_vec1()?;
    print_ascii_8x8("Ket qua DDIM (10 buoc):", &ddim_vec);

    Ok(())
}

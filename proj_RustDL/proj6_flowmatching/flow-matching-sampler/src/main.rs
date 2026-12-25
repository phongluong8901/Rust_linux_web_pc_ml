use candle_core::{DType, Device, Module, Result, Tensor};
use candle_nn::{linear, ops::silu, AdamW, Linear, Optimizer, ParamsAdamW, VarBuilder, VarMap};

// ============================================================================
// DỰ ÁN 6.3: RECTIFIED FLOW / FLOW MATCHING SAMPLER (CANDLE)
//
// Tại sao SD3 và Flux bỏ DDPM để chuyển sang Flow Matching (Rectified Flow)?
//   - DDPM thêm nhiễu theo lịch trình cong -> lúc sinh ảnh phải đi hàng chục bước nhỏ.
//   - Flow Matching nối thẳng nhiễu x_0 ~ N(0, I) (t=0) tới ảnh thật x_1 (t=1)
//     bằng phép nội suy tuyến tính đơn giản:
//       x_t = (1 - t) * x_0 + t * x_1,    với t thuộc [0, 1]
//
//   1. Vận tốc mục tiêu (Target Velocity):
//      Lấy đạo hàm x_t theo t -> vận tốc là hằng số dọc theo đường thẳng:
//       v_target = dx_t / dt = x_1 - x_0
//
//   2. Huấn luyện (Conditional Flow Matching Loss):
//      Mạng v_theta(x_t, t) học dự đoán vector vận tốc:
//       Loss = MSE(v_theta(x_t, t), x_1 - x_0)
//
//   3. Sinh ảnh bằng bộ giải ODE (đi từ t = 0 -> t = 1 với bước nhảy dt = 1 / N):
//      - Euler (bậc 1):
//          x_{t + dt} = x_t + dt * v_theta(x_t, t)
//      - Midpoint / RK2 (bậc 2 - chính xác hơn cùng số bước):
//          x_mid      = x_t + (dt / 2) * v_theta(x_t, t)
//          x_{t + dt} = x_t + dt * v_theta(x_mid, t + dt / 2)
// ============================================================================

/// Tạo Sinusoidal Time Embedding cho thời gian liên tục t trong [0.0, 1.0]
fn time_embedding(t: f32, batch: usize, dim: usize, device: &Device) -> Result<Tensor> {
    let half = dim / 2;
    let mut emb = Vec::with_capacity(dim);
    // Nhân t với 100.0 để trải rộng góc pha của sin/cos trên đoạn [0, 1]
    let t_scaled = t * 100.0;
    for i in 0..half {
        let freq = 1000.0f32.powf(-(i as f32) / (half as f32));
        emb.push((t_scaled * freq).sin());
    }
    for i in 0..half {
        let freq = 1000.0f32.powf(-(i as f32) / (half as f32));
        emb.push((t_scaled * freq).cos());
    }
    Tensor::from_vec(emb, (1, dim), device)?.broadcast_as((batch, dim))
}

/// Mạng dự đoán trường vận tốc v_theta(x_t, t)
struct VelocityNet {
    t_dim: usize,
    fc1: Linear,
    fc2: Linear,
    fc3: Linear,
}

impl VelocityNet {
    fn new(img_dim: usize, t_dim: usize, hidden_dim: usize, vb: VarBuilder) -> Result<Self> {
        Ok(Self {
            t_dim,
            fc1: linear(img_dim + t_dim, hidden_dim, vb.pp("fc1"))?,
            fc2: linear(hidden_dim, hidden_dim, vb.pp("fc2"))?,
            fc3: linear(hidden_dim, img_dim, vb.pp("fc3"))?,
        })
    }

    fn forward(&self, x_t: &Tensor, t: f32) -> Result<Tensor> {
        let (b, _) = x_t.dims2()?;
        let t_emb = time_embedding(t, b, self.t_dim, x_t.device())?;
        let inp = Tensor::cat(&[x_t, &t_emb], 1)?;

        let h = silu(&self.fc1.forward(&inp)?)?;
        let h = silu(&self.fc2.forward(&h)?)?;
        self.fc3.forward(&h)
    }
}

/// Bộ giải ODE bậc 1: Euler Method (t: 0.0 -> 1.0)
fn sample_euler(model: &VelocityNet, x0: &Tensor, steps: usize) -> Result<Tensor> {
    let dt = 1.0 / (steps as f64);
    let mut x = x0.clone();

    for i in 0..steps {
        let t = (i as f32) / (steps as f32);
        let v = model.forward(&x, t)?;
        x = (x + (v * dt)?)?;
    }
    Ok(x)
}

/// Bộ giải ODE bậc 2: Midpoint Method (RK2) (t: 0.0 -> 1.0)
/// Tính vận tốc tại điểm giữa bước nhảy -> giảm mạnh sai số tích phân
fn sample_midpoint(model: &VelocityNet, x0: &Tensor, steps: usize) -> Result<Tensor> {
    let dt = 1.0 / (steps as f64);
    let mut x = x0.clone();

    for i in 0..steps {
        let t = (i as f32) / (steps as f32);
        let t_mid = t + 0.5 * (dt as f32);

        // Bước 1: Nhích nửa bước để ước lượng điểm giữa x_mid
        let v1 = model.forward(&x, t)?;
        let x_mid = (&x + (&v1 * (0.5 * dt))?)?;

        // Bước 2: Dùng vận tốc tại điểm giữa để nhảy trọn 1 bước dt
        let v_mid = model.forward(&x_mid, t_mid)?;
        x = (x + (v_mid * dt)?)?;
    }
    Ok(x)
}

/// Tạo ảnh đích 8x8 hình chữ X chuẩn hóa trong [-1.0, 1.0]
fn make_x_image(batch: usize, device: &Device) -> Result<Tensor> {
    let mut single = Vec::with_capacity(64);
    for r in 0..8 {
        for c in 0..8 {
            let on = r == c || r + c == 7;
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
    let batch_size = 16;
    let x1_batch = make_x_image(batch_size, &device)?; // Ảnh thật (t = 1)

    let varmap = VarMap::new();
    let vb = VarBuilder::from_varmap(&varmap, DType::F32, &device);
    let model = VelocityNet::new(64, 16, 128, vb.pp("flow"))?;

    let mut opt = AdamW::new(
        varmap.all_vars(),
        ParamsAdamW {
            lr: 0.005,
            ..Default::default()
        },
    )?;

    // ========================================================================
    // 1. HUẤN LUYỆN RECTIFIED FLOW (VELOCITY MATCHING)
    // ========================================================================
    println!("=== 1. TRAIN RECTIFIED FLOW / FLOW MATCHING ===");
    for step in 1..=500 {
        // Lấy thời gian t phủ đều trên [0, 1)
        let t = ((step * 37) % 100) as f32 / 100.0;
        let x0 = Tensor::randn(0f32, 1.0, (batch_size, 64), &device)?; // Nhiễu (t = 0)

        // Nội suy đường thẳng: x_t = (1 - t) * x_0 + t * x_1
        let x_t = ((&x0 * (1.0 - t as f64))? + (&x1_batch * (t as f64))?)?;

        // Vận tốc mục tiêu dọc đường thẳng: v_target = x_1 - x_0
        let v_target = (&x1_batch - &x0)?;

        let v_pred = model.forward(&x_t, t)?;
        let loss = (v_pred - &v_target)?.sqr()?.mean_all()?;
        opt.backward_step(&loss)?;

        if step == 1 || step % 125 == 0 {
            println!(
                "  Step {:3}: velocity_MSE = {:.5}",
                step,
                loss.to_scalar::<f32>()?
            );
        }
    }

    // ========================================================================
    // 2. SINH ẢNH TỪ NHIỄU THUẦN CHỈ VỚI 5 BƯỚC (EULER vs MIDPOINT ODE)
    // ========================================================================
    let init_noise = Tensor::randn(0f32, 1.0, (1, 64), &device)?;
    let target_single = make_x_image(1, &device)?;
    let steps = 5;

    let euler_out = sample_euler(&model, &init_noise, steps)?;
    let euler_mse = (&euler_out - &target_single)?
        .sqr()?
        .mean_all()?
        .to_scalar::<f32>()?;

    let midpoint_out = sample_midpoint(&model, &init_noise, steps)?;
    let midpoint_mse = (&midpoint_out - &target_single)?
        .sqr()?
        .mean_all()?
        .to_scalar::<f32>()?;

    println!("\n=== 2. SO SANH BO GIAI ODE CHI VOI {steps} BUOC ===");
    println!(
        "  Euler    ({steps} buoc) | MSE voi anh goc = {:.5}",
        euler_mse
    );
    println!(
        "  Midpoint ({steps} buoc) | MSE voi anh goc = {:.5}\n",
        midpoint_mse
    );

    let euler_vec: Vec<f32> = euler_out.flatten_all()?.to_vec1()?;
    let mid_vec: Vec<f32> = midpoint_out.flatten_all()?.to_vec1()?;
    print_ascii_8x8("Ket qua Euler ODE (5 buoc):", &euler_vec);
    print_ascii_8x8("Ket qua Midpoint ODE (5 buoc):", &mid_vec);

    Ok(())
}

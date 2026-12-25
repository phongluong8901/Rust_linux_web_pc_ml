use burn::backend::{Autodiff, NdArray};
use burn::nn::{Linear, LinearConfig, Relu};
use burn::optim::{AdamConfig, GradientsParams, Optimizer};
use burn::prelude::*;
use burn::tensor::activation::sigmoid;
use burn::tensor::{Distribution, TensorData};

// ============================================================================
// DỰ ÁN 6.1: VARIATIONAL AUTOENCODER — VAE LATENT SPACE (BURN)
//
// Tại sao Stable Diffusion / Flux phải dùng VAE trước khi khuếch tán (Diffusion)?
//   - Chạy Diffusion trực tiếp trên ảnh pixel 512x512x3 cực kỳ nặng.
//   - VAE nén ảnh từ không gian pixel xuống không gian ẩn (Latent Space) nhỏ hơn
//     nhiều lần nhưng vẫn giữ trọn cấu trúc hình học của ảnh.
//
// 3 trụ cột toán học của VAE (Kingma & Welling, 2013):
//   1. Encoder xuất ra phân phối (mu, log_var) thay vì 1 điểm z cố định.
//   2. Reparameterization Trick (để lan truyền ngược được qua bước lấy mẫu):
//        std = exp(0.5 * log_var)
//        z   = mu + eps * std,    với eps ~ Normal(0, 1)
//   3. Hàm mất mát ELBO = Reconstruction Loss + beta * KL Divergence:
//        L_recon = sum_pixel((x_hat - x)^2)
//        L_KL    = -0.5 * sum_latent(1 + log_var - mu^2 - exp(log_var))
//      KL Loss kéo mọi vector ẩn về gần phân phối chuẩn N(0, I) -> không gian ẩn
//      liên tục, lấy bừa 1 điểm z ~ N(0, I) đưa vào Decoder vẫn sinh ra ảnh hợp lý!
// ============================================================================

#[derive(Module, Debug)]
struct MiniVae<B: Backend> {
    // --- Encoder: 64 -> 32 -> (mu: latent_dim, log_var: latent_dim) ---
    enc_fc: Linear<B>,
    fc_mu: Linear<B>,
    fc_logvar: Linear<B>,

    // --- Decoder: latent_dim -> 32 -> 64 ---
    dec_fc1: Linear<B>,
    dec_fc2: Linear<B>,

    relu: Relu,
}

impl<B: Backend> MiniVae<B> {
    fn new(input_dim: usize, hidden_dim: usize, latent_dim: usize, device: &B::Device) -> Self {
        Self {
            enc_fc: LinearConfig::new(input_dim, hidden_dim).init(device),
            fc_mu: LinearConfig::new(hidden_dim, latent_dim).init(device),
            fc_logvar: LinearConfig::new(hidden_dim, latent_dim).init(device),

            dec_fc1: LinearConfig::new(latent_dim, hidden_dim).init(device),
            dec_fc2: LinearConfig::new(hidden_dim, input_dim).init(device),

            relu: Relu::new(),
        }
    }

    /// Encoder: nén ảnh đầu vào x [B, 64] -> (mu, log_var) cỡ [B, latent_dim]
    fn encode(&self, x: Tensor<B, 2>) -> (Tensor<B, 2>, Tensor<B, 2>) {
        let h = self.relu.forward(self.enc_fc.forward(x));
        let mu = self.fc_mu.forward(h.clone());
        let log_var = self.fc_logvar.forward(h);
        (mu, log_var)
    }

    /// Reparameterization Trick: z = mu + eps * exp(0.5 * log_var)
    fn reparameterize(&self, mu: Tensor<B, 2>, log_var: Tensor<B, 2>) -> Tensor<B, 2> {
        let std = (log_var * 0.5).exp();
        let eps = Tensor::random(mu.shape(), Distribution::Normal(0.0, 1.0), &mu.device());
        mu + eps * std
    }

    /// Decoder: giải nén vector ẩn z [B, latent_dim] -> ảnh tái tạo [B, 64] trong [0, 1]
    fn decode(&self, z: Tensor<B, 2>) -> Tensor<B, 2> {
        let h = self.relu.forward(self.dec_fc1.forward(z));
        sigmoid(self.dec_fc2.forward(h))
    }

    /// Forward đầy đủ: trả về (ảnh tái tạo, mu, log_var)
    fn forward(&self, x: Tensor<B, 2>) -> (Tensor<B, 2>, Tensor<B, 2>, Tensor<B, 2>) {
        let (mu, log_var) = self.encode(x);
        let z = self.reparameterize(mu.clone(), log_var.clone());
        let recon = self.decode(z);
        (recon, mu, log_var)
    }
}

/// Tính ELBO Loss = Reconstruction Loss (MSE) + beta * KL Divergence
fn vae_loss<B: Backend>(
    recon: Tensor<B, 2>,
    target: Tensor<B, 2>,
    mu: Tensor<B, 2>,
    log_var: Tensor<B, 2>,
    beta: f32,
) -> (Tensor<B, 1>, f32, f32) {
    // 1. Sai số tái tạo (tổng bình phương sai lệch trên 64 pixel, trung bình theo batch)
    let recon_loss = (recon - target).powf_scalar(2.0).sum_dim(1).mean();

    // 2. KL Divergence giữa N(mu, sigma^2) và chuẩn tắc N(0, 1):
    //    KL = -0.5 * sum(1 + log_var - mu^2 - exp(log_var))
    let kl_elem =
        Tensor::ones_like(&log_var) + log_var.clone() - mu.powf_scalar(2.0) - log_var.exp();
    let kl_loss = kl_elem.sum_dim(1).mean() * -0.5;

    let r_val = recon_loss.clone().into_scalar().elem::<f32>();
    let k_val = kl_loss.clone().into_scalar().elem::<f32>();
    let total = recon_loss + kl_loss * beta;
    (total, r_val, k_val)
}

/// Tạo tập 4 mẫu hình học 8x8 kinh điển (Dấu cộng, Hình vuông rỗng, Thanh ngang, Thanh dọc)
fn make_pattern_dataset<B: Backend>(device: &B::Device) -> Tensor<B, 2> {
    let mut data = Vec::with_capacity(4 * 64);

    // Mẫu 0: Dấu cộng (+)
    for r in 0..8 {
        for c in 0..8 {
            let on = (r == 3 || r == 4) || (c == 3 || c == 4);
            data.push(if on { 1.0f32 } else { 0.0 });
        }
    }
    // Mẫu 1: Khung vuông rỗng ([])
    for r in 0..8 {
        for c in 0..8 {
            let on = (r == 1 || r == 6) && (1..=6).contains(&c)
                || (c == 1 || c == 6) && (1..=6).contains(&r);
            data.push(if on { 1.0f32 } else { 0.0 });
        }
    }
    // Mẫu 2: Hai thanh ngang (=)
    for r in 0..8 {
        for c in 0..8 {
            let on = r == 2 || r == 5;
            data.push(if on { 1.0f32 } else { 0.0 });
        }
    }
    // Mẫu 3: Hai thanh dọc (||)
    for r in 0..8 {
        for c in 0..8 {
            let on = c == 2 || c == 5;
            data.push(if on { 1.0f32 } else { 0.0 });
        }
    }

    Tensor::from_data(TensorData::new(data, [4, 64]), device)
}

/// In ảnh 8x8 ra terminal bằng ký tự ASCII để quan sát trực quan
fn print_ascii_8x8(title: &str, pixels: &[f32]) {
    println!("  {}", title);
    for r in 0..8 {
        print!("    ");
        for c in 0..8 {
            let v = pixels[r * 8 + c];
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

fn main() {
    type MyBackend = Autodiff<NdArray<f32>>;
    let device = Default::default();

    let (input_dim, hidden_dim, latent_dim) = (64, 32, 4);
    let beta = 0.05; // Trọng số KL (Beta-VAE)

    let x = make_pattern_dataset::<MyBackend>(&device);
    let mut vae = MiniVae::<MyBackend>::new(input_dim, hidden_dim, latent_dim, &device);
    let mut optim = AdamConfig::new().init();

    println!("=== 1. TRAIN MINI VAE (64 px -> latent {latent_dim} -> 64 px, beta={beta}) ===");
    for step in 1..=300 {
        let (recon, mu, log_var) = vae.forward(x.clone());
        let (loss, r_val, k_val) = vae_loss(recon, x.clone(), mu, log_var, beta);

        let grads = GradientsParams::from_grads(loss.backward(), &vae);
        vae = optim.step(0.02, vae, grads);

        if step == 1 || step % 100 == 0 {
            println!(
                "  Step {:3}: total_loss={:.4} | recon_mse={:.4} | kl_div={:.4}",
                step,
                loss.into_scalar(),
                r_val,
                k_val
            );
        }
    }

    // ========================================================================
    // 2. KIỂM CHỨNG TÁI TẠO (RECONSTRUCTION) QUA KHÔNG GIAN ẨN 4 CHIỀU
    // ========================================================================
    println!("\n=== 2. SO SANH ANH GOC vs ANH TAI TAO (NEN 16x TU 64 -> 4 CHIEU) ===");
    let (mu, _) = vae.encode(x.clone());
    let recon_clean = vae.decode(mu.clone());

    let orig_vec: Vec<f32> = x.slice([0..1, 0..64]).into_data().to_vec().unwrap();
    let recon_vec: Vec<f32> = recon_clean
        .slice([0..1, 0..64])
        .into_data()
        .to_vec()
        .unwrap();
    print_ascii_8x8("Anh goc #0 (Dau cong):", &orig_vec);
    print_ascii_8x8("Anh tai tao #0 tu Latent 4D:", &recon_vec);

    // ========================================================================
    // 3. SINH ẢNH MỚI TỪ NHIỄU GAUSSIAN z ~ N(0, I) (GENERATIVE SAMPLING)
    // ========================================================================
    println!("\n=== 3. SINH ANH MOI TU NHIEU NGAU NHIEN z ~ N(0, I) ===");
    let z_rand =
        Tensor::<MyBackend, 2>::random([1, latent_dim], Distribution::Normal(0.0, 1.0), &device);
    let gen_vec: Vec<f32> = vae.decode(z_rand).into_data().to_vec().unwrap();
    print_ascii_8x8("Anh sinh moi tu vector z ngau nhien:", &gen_vec);
}

// Bước 3: Chạy kiểm chứng
// Bash

// cargo run --release
// Bạn sẽ thấy recon_mse tụt mạnh, ảnh dấu cộng ## được nén từ 64 pixel xuống chỉ còn 4 số thực rồi giải nén lại khớp nguyên hình dạng, đồng thời Decoder có thể nhận vector nhiễu ngẫu nhiên z ~ N(0, I) để sinh ra hình ảnh mới.

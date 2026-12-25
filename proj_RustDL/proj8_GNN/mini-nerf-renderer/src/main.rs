use std::f32::consts::PI;

use candle_core::{DType, Device, Module, Result, Tensor};
use candle_nn::{linear, ops::sigmoid, AdamW, Linear, Optimizer, ParamsAdamW, VarBuilder, VarMap};

// ============================================================================
// DỰ ÁN 8.3: MINI-NERF RENDERER (POSITIONAL ENCODING + VOLUME RENDERING)
//
// Nguyên lý cốt lõi của NeRF (Neural Radiance Fields):
//   - Biểu diễn toàn bộ cảnh 3D bằng 1 mạng MLP duy nhất: F(x, y, z) -> (RGB, sigma)
//     trong đó `sigma >= 0` là mật độ vật chất tại điểm (x, y, z).
//   - Để render 1 pixel trên ảnh 2D từ camera tại vị trí `o` theo hướng tia `d`:
//     1. Lấy N mẫu dọc theo tia: p_i = o + t_i * d  (từ t_near đến t_far).
//     2. Mã hóa Positional Encoding (Fourier Features) cho từng điểm p_i.
//     3. Đưa qua NeRF MLP lấy (rgb_i, sigma_i).
//     4. Tích phân Volume Rendering (khả vi để lan truyền ngược từ ảnh 2D về 3D):
//          alpha_i = 1 - exp(-sigma_i * delta_i)       (độ đục tại đoạn i)
//          T_i     = exp(-sum_{j < i} sigma_j * delta_j) (ánh sáng lọt qua đến i)
//          w_i     = T_i * alpha_i                     (trọng số đóng góp của điểm i)
//          C(ray)  = sum_i (w_i * rgb_i)               (màu pixel 2D cuối cùng)
// ============================================================================

/// Mã hóa Fourier Positional Encoding cho tọa độ 3D [N, 3] -> [N, 3 * (1 + 2 * num_freqs)]
fn positional_encoding(pts: &Tensor, num_freqs: usize) -> Result<Tensor> {
    let mut parts = vec![pts.clone()];
    for k in 0..num_freqs {
        let freq = (2.0f64).powi(k as i32) * (PI as f64);
        let scaled = (pts * freq)?;
        parts.push(scaled.sin()?);
        parts.push(scaled.cos()?);
    }
    let refs: Vec<&Tensor> = parts.iter().collect();
    Tensor::cat(&refs, 1)
}

/// Mạng MLP NeRF tối giản: nhận tọa độ đã mã hóa -> xuất (RGB [0..1], sigma >= 0)
struct MiniNerfMlp {
    fc1: Linear,
    fc2: Linear,
    fc3: Linear,
    head: Linear, // 4 kênh: [R, G, B, sigma]
    num_freqs: usize,
}

impl MiniNerfMlp {
    fn new(num_freqs: usize, hidden_dim: usize, vb: VarBuilder) -> Result<Self> {
        let in_dim = 3 * (1 + 2 * num_freqs);
        Ok(Self {
            fc1: linear(in_dim, hidden_dim, vb.pp("fc1"))?,
            fc2: linear(hidden_dim, hidden_dim, vb.pp("fc2"))?,
            fc3: linear(hidden_dim, hidden_dim, vb.pp("fc3"))?,
            head: linear(hidden_dim, 4, vb.pp("head"))?,
            num_freqs,
        })
    }

    /// pts: [M, 3] -> (rgb: [M, 3], sigma: [M, 1])
    fn forward(&self, pts: &Tensor) -> Result<(Tensor, Tensor)> {
        let enc = positional_encoding(pts, self.num_freqs)?;
        let h = self.fc1.forward(&enc)?.relu()?;
        let h = self.fc2.forward(&h)?.relu()?;
        let h = self.fc3.forward(&h)?.relu()?;
        let out = self.head.forward(&h)?;

        let rgb = sigmoid(&out.narrow(1, 0, 3)?)?; // Màu trong [0, 1]
        let sigma = out.narrow(1, 3, 1)?.relu()?; // Mật độ >= 0
        Ok((rgb, sigma))
    }
}

/// Toán tử vec3 gọn nhẹ để dựng hệ trục camera 3D (look-at)
fn sub3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn cross3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn norm3(a: [f32; 3]) -> [f32; 3] {
    let len = (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt().max(1e-8);
    [a[0] / len, a[1] / len, a[2] / len]
}

/// Tạo toàn bộ điểm lấy mẫu 3D dọc theo tia cho 1 góc đặt camera `cam_pos` nhìn về tâm (0,0,0)
/// Trả về tensor `pts` có shape [H * W * n_samples, 3] và bước nhảy `delta`
fn build_camera_sample_points(
    cam_pos: [f32; 3],
    img_size: usize,
    n_samples: usize,
    t_near: f32,
    t_far: f32,
    device: &Device,
) -> Result<(Tensor, f32)> {
    let forward = norm3(sub3([0.0, 0.0, 0.0], cam_pos));
    let world_up = if forward[1].abs() > 0.95 {
        [0.0, 0.0, 1.0]
    } else {
        [0.0, 1.0, 0.0]
    };
    let right = norm3(cross3(forward, world_up));
    let up = norm3(cross3(right, forward));

    let delta = (t_far - t_near) / (n_samples as f32);
    let n_rays = img_size * img_size;
    let mut pts = Vec::with_capacity(n_rays * n_samples * 3);

    for r in 0..img_size {
        for c in 0..img_size {
            // Tọa độ màn ảnh u, v trong [-0.75, 0.75] (tương đương góc nhìn FOV)
            let u = ((c as f32 + 0.5) / img_size as f32 - 0.5) * 1.5;
            let v = (0.5 - (r as f32 + 0.5) / img_size as f32) * 1.5;

            let dir = norm3([
                forward[0] + u * right[0] + v * up[0],
                forward[1] + u * right[1] + v * up[1],
                forward[2] + u * right[2] + v * up[2],
            ]);

            for s in 0..n_samples {
                let t = t_near + (s as f32 + 0.5) * delta;
                pts.push(cam_pos[0] + t * dir[0]);
                pts.push(cam_pos[1] + t * dir[1]);
                pts.push(cam_pos[2] + t * dir[2]);
            }
        }
    }

    let tensor = Tensor::from_vec(pts, (n_rays * n_samples, 3), device)?;
    Ok((tensor, delta))
}

/// Tạo ma trận tam giác dưới nghiêm ngặt chuyển vị `L^T` cỡ [S, S] (L^T[j, i] = 1 nếu j < i)
/// Dùng để tính tổng tích lũy sum_{j < i} (sigma_j * delta) hoàn toàn khả vi!
fn strict_lower_tri_t(n_samples: usize, device: &Device) -> Result<Tensor> {
    let mut m = vec![0.0f32; n_samples * n_samples];
    for j in 0..n_samples {
        for i in (j + 1)..n_samples {
            m[j * n_samples + i] = 1.0;
        }
    }
    Tensor::from_vec(m, (n_samples, n_samples), device)
}

/// Differentiable Volume Rendering: biến (rgb, sigma) dọc theo tia -> màu ảnh 2D [n_rays, 3]
fn volume_render(
    rgb: &Tensor,
    sigma: &Tensor,
    n_rays: usize,
    n_samples: usize,
    delta: f32,
    tril_t: &Tensor,
) -> Result<Tensor> {
    let rgb = rgb.reshape((n_rays, n_samples, 3))?;
    let sigma_delta = (sigma.reshape((n_rays, n_samples))? * (delta as f64))?;

    // 1. Độ đục tại từng điểm mẫu: alpha_i = 1 - exp(-sigma_i * delta)
    let alpha = (Tensor::ones_like(&sigma_delta)? - sigma_delta.neg()?.exp()?)?;

    // 2. Độ truyền qua: T_i = exp(-sum_{j < i} sigma_j * delta)
    let cum_sd = sigma_delta.matmul(tril_t)?;
    let transmittance = cum_sd.neg()?.exp()?;

    // 3. Trọng số và tích phân màu dọc tia: C = sum_i (T_i * alpha_i * rgb_i)
    let weights = (transmittance * alpha)?.unsqueeze(2)?; // [n_rays, n_samples, 1]
    weights.broadcast_mul(&rgb)?.sum(1) // [n_rays, 3]
}

/// Cảnh 3D thật (Ground Truth) dùng để tạo ảnh 2D từ mọi góc camera:
/// Gồm 1 khối cầu ở tâm (0,0,0) bán kính 0.65 và 1 khối cầu nhỏ lệch tâm ở (0.55, 0.35, 0.0)
fn render_ground_truth_view(
    pts: &Tensor,
    n_rays: usize,
    n_samples: usize,
    delta: f32,
    tril_t: &Tensor,
    device: &Device,
) -> Result<Tensor> {
    let coords: Vec<f32> = pts.flatten_all()?.to_vec1()?;
    let m = n_rays * n_samples;
    let mut rgb_vec = Vec::with_capacity(m * 3);
    let mut sigma_vec = Vec::with_capacity(m);

    for i in 0..m {
        let (x, y, z) = (coords[i * 3], coords[i * 3 + 1], coords[i * 3 + 2]);
        let d1 = (x * x + y * y + z * z).sqrt();
        let d2 = ((x - 0.55).powi(2) + (y - 0.35).powi(2) + z * z).sqrt();

        if d1 < 0.62 {
            // Khối cầu chính: mật độ cao, màu chuyển sắc theo tọa độ 3D
            sigma_vec.push(12.0f32);
            rgb_vec.push(0.5 + 0.5 * x);
            rgb_vec.push(0.5 + 0.5 * y);
            rgb_vec.push(0.75);
        } else if d2 < 0.32 {
            // Khối cầu vệ tinh nhỏ: giúp kiểm chứng góc nhìn 3D thay đổi rõ rệt
            sigma_vec.push(12.0f32);
            rgb_vec.push(0.95);
            rgb_vec.push(0.65);
            rgb_vec.push(0.2);
        } else {
            sigma_vec.push(0.0f32);
            rgb_vec.push(0.0);
            rgb_vec.push(0.0);
            rgb_vec.push(0.0);
        }
    }

    let gt_rgb = Tensor::from_vec(rgb_vec, (m, 3), device)?;
    let gt_sigma = Tensor::from_vec(sigma_vec, (m, 1), device)?;
    volume_render(&gt_rgb, &gt_sigma, n_rays, n_samples, delta, tril_t)
}

/// In ảnh 2D [img_size x img_size] ra terminal bằng ASCII Art theo độ sáng trung bình RGB
fn print_ascii_view(title: &str, rgb_flat: &[f32], img_size: usize) {
    println!("  {}", title);
    for r in 0..img_size {
        print!("    ");
        for c in 0..img_size {
            let idx = (r * img_size + c) * 3;
            let lum = (rgb_flat[idx] + rgb_flat[idx + 1] + rgb_flat[idx + 2]) / 3.0;
            let ch = if lum > 0.65 {
                "##"
            } else if lum > 0.40 {
                "++"
            } else if lum > 0.15 {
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
    let (img_size, n_samples, num_freqs) = (12usize, 16usize, 4usize);
    let n_rays = img_size * img_size;
    let (t_near, t_far) = (1.2f32, 3.8f32);

    let tril_t = strict_lower_tri_t(n_samples, &device)?;

    // 1. Tạo tập dữ liệu huấn luyện gồm 3 góc camera 2D (Trước, Phải, Trên)
    let train_cams = [
        [0.0f32, 0.0, 2.5], // Góc nhìn mặt trước
        [2.5f32, 0.0, 0.0], // Góc nhìn bên phải
        [0.0f32, 2.5, 0.2], // Góc nhìn từ trên xuống
    ];

    let mut train_views = Vec::new();
    for &cam in &train_cams {
        let (pts, delta) =
            build_camera_sample_points(cam, img_size, n_samples, t_near, t_far, &device)?;
        let gt_img = render_ground_truth_view(&pts, n_rays, n_samples, delta, &tril_t, &device)?;
        train_views.push((pts, delta, gt_img));
    }

    // 2. Khởi tạo mạng Mini-NeRF
    let varmap = VarMap::new();
    let vb = VarBuilder::from_varmap(&varmap, DType::F32, &device);
    let nerf = MiniNerfMlp::new(num_freqs, 64, vb.pp("nerf"))?;

    let mut opt = AdamW::new(
        varmap.all_vars(),
        ParamsAdamW {
            lr: 0.01,
            ..Default::default()
        },
    )?;

    println!(
        "=== 1. TRAIN MINI-NERF ({} goc nhin 2D, {}x{} px, {} samples/ray) ===",
        train_cams.len(),
        img_size,
        img_size,
        n_samples
    );
    for step in 1..=120 {
        let (pts, delta, gt_img) = &train_views[step % train_views.len()];
        let (rgb, sigma) = nerf.forward(pts)?;
        let pred_img = volume_render(&rgb, &sigma, n_rays, n_samples, *delta, &tril_t)?;

        let loss = (pred_img - gt_img)?.sqr()?.mean_all()?;
        opt.backward_step(&loss)?;

        if step == 1 || step % 40 == 0 {
            let mse = loss.to_scalar::<f32>()?;
            let psnr = -10.0 * mse.max(1e-8).log10();
            println!(
                "  Step {:3}: photo_MSE = {:.5} | PSNR = {:5.2} dB",
                step, mse, psnr
            );
        }
    }

    // ========================================================================
    // 3. TÁI TẠO GÓC NHÌN MỚI CHƯA TỪNG THẤY (NOVEL VIEW SYNTHESIS)
    //    Đặt camera ở góc chéo 45 độ [1.8, 1.0, 1.8] không có trong tập train!
    // ========================================================================
    println!("\n=== 2. NOVEL VIEW SYNTHESIS (GOC CAMERA CHEO CHUA TUNG THAY) ===");
    let novel_cam = [1.8f32, 1.0, 1.8];
    let (novel_pts, delta) =
        build_camera_sample_points(novel_cam, img_size, n_samples, t_near, t_far, &device)?;
    let gt_novel =
        render_ground_truth_view(&novel_pts, n_rays, n_samples, delta, &tril_t, &device)?;

    let (rgb_n, sigma_n) = nerf.forward(&novel_pts)?;
    let pred_novel = volume_render(&rgb_n, &sigma_n, n_rays, n_samples, delta, &tril_t)?;

    let novel_mse = (&pred_novel - &gt_novel)?
        .sqr()?
        .mean_all()?
        .to_scalar::<f32>()?;
    let novel_psnr = -10.0 * novel_mse.max(1e-8).log10();
    println!(
        "  Novel View MSE = {:.5} | PSNR = {:.2} dB\n",
        novel_mse, novel_psnr
    );

    let gt_vec: Vec<f32> = gt_novel.flatten_all()?.to_vec1()?;
    let pred_vec: Vec<f32> = pred_novel.flatten_all()?.to_vec1()?;
    print_ascii_view("Ground Truth (Goc cheo 45 do):", &gt_vec, img_size);
    print_ascii_view("NeRF Render  (Goc cheo 45 do):", &pred_vec, img_size);

    Ok(())
}

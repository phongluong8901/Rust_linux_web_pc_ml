use burn::backend::{Autodiff, NdArray};
use burn::nn::loss::CrossEntropyLossConfig;
use burn::nn::{Linear, LinearConfig, Relu};
use burn::optim::{AdamConfig, GradientsParams, Optimizer};
use burn::prelude::*;
use burn::tensor::TensorData;

// ============================================================================
// DỰ ÁN 7.2: CONTRASTIVE CLIP LOSS (SYMMETRIC InfoNCE - BURN)
//
// Nguyên lý cốt lõi của CLIP (Contrastive Language-Image Pre-training):
//   - Có 2 bộ mã hóa riêng biệt: ImageEncoder (ảnh -> vector d) và
//     TextEncoder (văn bản -> vector d).
//   - Với 1 batch gồm N cặp (ảnh_i, văn_bản_i) khớp nhau:
//     1. Chuẩn hóa L2 cả 2 tập vector về độ dài 1:
//          I_e = I / ||I||_2,   T_e = T / ||T||_2
//     2. Tính ma trận Cosine Similarity [N, N] nhân với logit_scale (1 / tau):
//          S = (I_e @ T_e^T) * scale
//        -> Đường chéo chính S[i, i] là N cặp ĐÚNG (Positive pairs).
//        -> N^2 - N ô còn lại S[i, j] (i != j) là cặp SAI (Negative pairs).
//     3. Hàm mất mát đối xứng InfoNCE (Symmetric Cross-Entropy):
//          labels = [0, 1, 2, ..., N-1]
//          L_img  = CrossEntropy(S, labels)        (ảnh i tìm đúng chữ i)
//          L_txt  = CrossEntropy(S^T, labels)      (chữ i tìm đúng ảnh i)
//          L_CLIP = 0.5 * (L_img + L_txt)
// ============================================================================

/// Nhánh chiếu (Projection Encoder) dùng chung kiến trúc MLP 2 lớp cho cả Ảnh và Văn bản
#[derive(Module, Debug)]
struct ProjectionEncoder<B: Backend> {
    fc1: Linear<B>,
    fc2: Linear<B>,
    relu: Relu,
}

impl<B: Backend> ProjectionEncoder<B> {
    fn new(in_dim: usize, hidden_dim: usize, embed_dim: usize, device: &B::Device) -> Self {
        Self {
            fc1: LinearConfig::new(in_dim, hidden_dim).init(device),
            fc2: LinearConfig::new(hidden_dim, embed_dim).init(device),
            relu: Relu::new(),
        }
    }

    /// Chiếu đầu vào sang không gian chung [N, embed_dim] và chuẩn hóa L2
    fn forward_normalized(&self, x: Tensor<B, 2>) -> Tensor<B, 2> {
        let h = self.relu.forward(self.fc1.forward(x));
        let emb = self.fc2.forward(h);

        // Chuẩn hóa L2 theo từng hàng: emb / sqrt(sum(emb^2) + eps)
        let norm = emb.clone().powf_scalar(2.0).sum_dim(1).sqrt() + 1e-8;
        emb / norm
    }
}

/// Mô hình Mini-CLIP gồm 2 nhánh độc lập: Image Encoder + Text Encoder
#[derive(Module, Debug)]
struct MiniClip<B: Backend> {
    image_encoder: ProjectionEncoder<B>,
    text_encoder: ProjectionEncoder<B>,
    logit_scale: f32, // Tương đương 1 / temperature (chuẩn CLIP thường ~10.0 - 14.3)
}

impl<B: Backend> MiniClip<B> {
    fn new(
        img_dim: usize,
        txt_dim: usize,
        embed_dim: usize,
        logit_scale: f32,
        device: &B::Device,
    ) -> Self {
        Self {
            image_encoder: ProjectionEncoder::new(img_dim, 32, embed_dim, device),
            text_encoder: ProjectionEncoder::new(txt_dim, 32, embed_dim, device),
            logit_scale,
        }
    }

    /// Trả về ma trận Cosine Similarity [N, N] (chưa nhân logit_scale)
    fn similarity_matrix(&self, img: Tensor<B, 2>, txt: Tensor<B, 2>) -> Tensor<B, 2> {
        let img_emb = self.image_encoder.forward_normalized(img); // [N, D]
        let txt_emb = self.text_encoder.forward_normalized(txt); // [N, D]
                                                                 // Tích vô hướng của 2 vector đã chuẩn hóa L2 chính là Cosine Similarity trong [-1, 1]
        img_emb.matmul(txt_emb.transpose())
    }

    /// Tính hàm mất mát đối xứng InfoNCE / CLIP Loss
    fn contrastive_loss(
        &self,
        img: Tensor<B, 2>,
        txt: Tensor<B, 2>,
        ce_loss: &burn::nn::loss::CrossEntropyLoss<B>,
    ) -> (Tensor<B, 1>, Tensor<B, 2>) {
        let [n, _] = img.dims();
        let device = img.device();

        let sim = self.similarity_matrix(img, txt); // [N, N] trong [-1, 1]
        let logits = sim.clone() * self.logit_scale;

        // Nhãn đúng cho cả 2 chiều đều là đường chéo chính: [0, 1, ..., N-1]
        let target_ids: Vec<i64> = (0..n as i64).collect();
        let targets = Tensor::<B, 1, Int>::from_data(TensorData::new(target_ids, [n]), &device);

        // Chiều 1: Mỗi hàng (ảnh i) chọn đúng cột (văn bản i)
        let loss_i2t = ce_loss.forward(logits.clone(), targets.clone());
        // Chiều 2: Mỗi cột (văn bản i) chọn đúng hàng (ảnh i) -> chuyển vị ma trận
        let loss_t2i = ce_loss.forward(logits.transpose(), targets);

        let total_loss = (loss_i2t + loss_t2i) * 0.5;
        (total_loss, sim)
    }
}

/// Tạo batch gồm 6 cặp (Ảnh 24 chiều, Văn bản 12 chiều) thuộc 6 khái niệm khác nhau
/// (Chó, Mèo, Xe hơi, Máy bay, Biển, Núi) - khác hoàn toàn không gian đặc trưng gốc
fn make_paired_dataset<B: Backend>(
    num_pairs: usize,
    img_dim: usize,
    txt_dim: usize,
    device: &B::Device,
) -> (Tensor<B, 2>, Tensor<B, 2>) {
    let mut img_data = Vec::with_capacity(num_pairs * img_dim);
    let mut txt_data = Vec::with_capacity(num_pairs * txt_dim);

    for i in 0..num_pairs {
        // Đặc trưng ảnh giả lập cho khái niệm i
        for d in 0..img_dim {
            let v = ((i as f32 + 1.0) * 1.7 + (d as f32) * 0.43).sin();
            img_data.push(v);
        }
        // Đặc trưng văn bản giả lập (không gian khác hẳn ảnh) cho cùng khái niệm i
        for d in 0..txt_dim {
            let v = ((i as f32 + 1.0) * 2.3 + (d as f32) * 0.61).cos();
            txt_data.push(v);
        }
    }

    let img = Tensor::from_data(TensorData::new(img_data, [num_pairs, img_dim]), device);
    let txt = Tensor::from_data(TensorData::new(txt_data, [num_pairs, txt_dim]), device);
    (img, txt)
}

/// In ma trận Cosine Similarity [N, N] ra terminal để quan sát đường chéo chính
fn print_sim_matrix<B: Backend>(title: &str, sim: Tensor<B, 2>) {
    let [n, _] = sim.dims();
    let vals: Vec<f32> = sim.into_data().to_vec().unwrap();
    println!("  {}", title);
    for r in 0..n {
        print!("    Row {r}: [");
        for c in 0..n {
            let sep = if c + 1 == n { "" } else { ", " };
            print!("{:+.2}{sep}", vals[r * n + c]);
        }
        println!("]");
    }
}

fn main() {
    type MyBackend = Autodiff<NdArray<f32>>;
    let device = Default::default();

    let (num_pairs, img_dim, txt_dim, embed_dim) = (6, 24, 12, 16);
    let logit_scale = 10.0; // 1 / temperature (tau = 0.1)

    let (img, txt) = make_paired_dataset::<MyBackend>(num_pairs, img_dim, txt_dim, &device);
    let mut clip = MiniClip::<MyBackend>::new(img_dim, txt_dim, embed_dim, logit_scale, &device);
    let mut optim = AdamConfig::new().init();
    let ce_loss = CrossEntropyLossConfig::new().init(&device);

    println!("=== TRAIN CONTRASTIVE CLIP LOSS (N={num_pairs} cap, embed_dim={embed_dim}) ===");

    // Xem ma trận tương đồng trước khi học (Step 0)
    let (_, sim_init) = clip.contrastive_loss(img.clone(), txt.clone(), &ce_loss);
    print_sim_matrix("Cosine Similarity TRUOC KHI HOC (Step 0):", sim_init);
    println!();

    for step in 1..=120 {
        let (loss, _) = clip.contrastive_loss(img.clone(), txt.clone(), &ce_loss);
        let grads = GradientsParams::from_grads(loss.backward(), &clip);
        clip = optim.step(0.015, clip, grads);

        if step == 1 || step % 40 == 0 {
            println!(
                "  Step {:3}: InfoNCE loss = {:.5}",
                step,
                loss.into_scalar()
            );
        }
    }

    // Xem ma trận tương đồng sau khi học (Step 120)
    println!();
    let (_, sim_final) = clip.contrastive_loss(img, txt, &ce_loss);
    print_sim_matrix("Cosine Similarity SAU KHI HOC (Step 120):", sim_final);
    println!("\n  -> Duong cheo chinh (cap khop) tien sat +1.00, cac cap lech bi day xuong am!");
}

use candle_core::{DType, Device, Result, Tensor};
use candle_nn::{
    conv2d, embedding, linear, loss, AdamW, Conv2d, Conv2dConfig, Embedding, Linear, Module,
    Optimizer, ParamsAdamW, VarBuilder, VarMap,
};
use std::collections::HashMap;
use std::time::Instant;

// =========================================================================
// PHẦN 1: TOKENIZER ĐƠN GIẢN (BIẾN CÂU MÔ TẢ THÀNH CHUỖI ID TOKEN)
// =========================================================================
struct SimpleTokenizer {
    vocab: HashMap<&'static str, u32>,
}

impl SimpleTokenizer {
    fn new() -> Self {
        let words = [
            "<pad>", "a", "photo", "of", "red", "sunset", "sky", "green", "forest", "tree", "blue",
            "ocean", "sea", "yellow", "desert", "sand", "bright", "dark", "nature",
        ];
        let mut vocab = HashMap::new();
        for (i, &w) in words.iter().enumerate() {
            vocab.insert(w, i as u32);
        }
        Self { vocab }
    }

    fn vocab_size(&self) -> usize {
        self.vocab.len()
    }

    // Mã hóa 1 câu thành vector cố định `max_len` token (thiếu thì đệm 0 = <pad>)
    fn encode(&self, text: &str, max_len: usize) -> Vec<u32> {
        let mut ids = vec![0u32; max_len];
        for (i, word) in text
            .to_lowercase()
            .split_whitespace()
            .take(max_len)
            .enumerate()
        {
            ids[i] = *self.vocab.get(word).unwrap_or(&0);
        }
        ids
    }
}

// =========================================================================
// PHẦN 2: VISION ENCODER (CNN NHỎ -> VECTOR ĐẶC TRƯNG ĐÃ CHUẨN HÓA L2)
// Nhận ảnh [B, 3, 16, 16] -> Conv -> ReLU -> GlobalAvgPool -> Projection -> [B, D]
// =========================================================================
struct VisionEncoder {
    conv1: Conv2d,
    conv2: Conv2d,
    proj: Linear,
}

impl VisionEncoder {
    fn new(embed_dim: usize, vb: VarBuilder) -> Result<Self> {
        let cfg = Conv2dConfig {
            padding: 1,
            ..Default::default()
        };
        let conv1 = conv2d(3, 16, 3, cfg, vb.pp("conv1"))?;
        let conv2 = conv2d(16, 32, 3, cfg, vb.pp("conv2"))?;
        let proj = linear(32, embed_dim, vb.pp("proj"))?;
        Ok(Self { conv1, conv2, proj })
    }

    fn forward(&self, images: &Tensor) -> Result<Tensor> {
        let x = self.conv1.forward(images)?.relu()?;
        let x = self.conv2.forward(&x)?.relu()?;
        // Global Average Pooling: [B, 32, 16, 16] -> [B, 32]
        let pooled = x.mean_keepdim(2)?.mean_keepdim(3)?.flatten_from(1)?;
        let emb = self.proj.forward(&pooled)?;
        l2_normalize(&emb)
    }
}

// =========================================================================
// PHẦN 3: TEXT ENCODER (EMBEDDING + MEAN POOLING -> VECTOR ĐÃ CHUẨN HÓA L2)
// Nhận token IDs [B, SeqLen] -> Embedding -> Mean Pooling -> Linear -> [B, D]
// =========================================================================
struct TextEncoder {
    token_emb: Embedding,
    fc1: Linear,
    proj: Linear,
}

impl TextEncoder {
    fn new(vocab_size: usize, embed_dim: usize, vb: VarBuilder) -> Result<Self> {
        let token_emb = embedding(vocab_size, 32, vb.pp("token_emb"))?;
        let fc1 = linear(32, 32, vb.pp("fc1"))?;
        let proj = linear(32, embed_dim, vb.pp("proj"))?;
        Ok(Self {
            token_emb,
            fc1,
            proj,
        })
    }

    fn forward(&self, token_ids: &Tensor) -> Result<Tensor> {
        // [B, SeqLen] -> [B, SeqLen, 32] -> lấy trung bình theo chiều SeqLen -> [B, 32]
        let x = self.token_emb.forward(token_ids)?.mean(1)?;
        let x = self.fc1.forward(&x)?.relu()?;
        let emb = self.proj.forward(&x)?;
        l2_normalize(&emb)
    }
}

// Chuẩn hóa L2 theo từng hàng: v_hat = v / (||v||_2 + 1e-6)
fn l2_normalize(x: &Tensor) -> Result<Tensor> {
    let norm = (x.sqr()?.sum_keepdim(1)?.sqrt()? + 1e-6)?;
    x.broadcast_div(&norm)
}

// =========================================================================
// PHẦN 4: MÔ HÌNH MINI-CLIP HOÀN CHỈNH & HÀM MẤT MÁT TƯƠNG PHẢN (INFONCE)
// =========================================================================
struct MiniClip {
    vision: VisionEncoder,
    text: TextEncoder,
}

impl MiniClip {
    fn new(vocab_size: usize, embed_dim: usize, vb: VarBuilder) -> Result<Self> {
        let vision = VisionEncoder::new(embed_dim, vb.pp("vision"))?;
        let text = TextEncoder::new(vocab_size, embed_dim, vb.pp("text"))?;
        Ok(Self { vision, text })
    }

    // Tính ma trận Cosine Similarity [N_img, N_txt]
    fn similarity_matrix(&self, images: &Tensor, tokens: &Tensor) -> Result<Tensor> {
        let img_emb = self.vision.forward(images)?;
        let txt_emb = self.text.forward(tokens)?;
        img_emb.matmul(&txt_emb.t()?)
    }

    // Symmetric InfoNCE Loss: ép đường chéo chính (cặp đúng) tiến về 1.0
    fn contrastive_loss(
        &self,
        images: &Tensor,
        tokens: &Tensor,
        device: &Device,
    ) -> Result<Tensor> {
        let batch_size = images.dim(0)?;
        // Nhân hệ số nhiệt độ (logit_scale = 10.0) để Softmax phân tách sắc nét hơn
        let logits_per_image = (self.similarity_matrix(images, tokens)? * 10.0)?;
        let logits_per_text = logits_per_image.t()?;

        // Nhãn đúng là đường chéo chính: [0, 1, 2, ..., batch_size - 1]
        let targets: Vec<u32> = (0..batch_size as u32).collect();
        let target_tensor = Tensor::from_vec(targets, (batch_size,), device)?;

        let loss_i = loss::cross_entropy(&logits_per_image, &target_tensor)?;
        let loss_t = loss::cross_entropy(&logits_per_text, &target_tensor)?;
        (loss_i + loss_t)? * 0.5
    }
}

// =========================================================================
// PHẦN 5: TẠO 4 CẶP (ẢNH RGB 16x16, CÂU MÔ TẢ) ĐỂ HUẤN LUYỆN MINI-CLIP
// =========================================================================
fn build_training_pairs(
    tokenizer: &SimpleTokenizer,
    device: &Device,
) -> Result<(Tensor, Tensor, Vec<&'static str>)> {
    let concepts: [([f32; 3], &str); 4] = [
        ([0.90, 0.25, 0.15], "a photo of red sunset sky"),
        ([0.15, 0.80, 0.20], "a photo of green forest tree"),
        ([0.10, 0.30, 0.90], "a photo of blue ocean sea"),
        ([0.92, 0.82, 0.20], "a photo of yellow desert sand"),
    ];

    let max_len = 6;
    let mut img_buf = Vec::with_capacity(concepts.len() * 3 * 16 * 16);
    let mut tok_buf = Vec::with_capacity(concepts.len() * max_len);
    let mut captions = Vec::new();

    for (rgb, caption) in concepts {
        // Tạo ảnh [3, 16, 16] theo tông màu đặc trưng của khái niệm
        for c in 0..3 {
            for _ in 0..(16 * 16) {
                img_buf.push(rgb[c]);
            }
        }
        tok_buf.extend(tokenizer.encode(caption, max_len));
        captions.push(caption);
    }

    let images = Tensor::from_vec(img_buf, (concepts.len(), 3, 16, 16), device)?;
    let tokens = Tensor::from_vec(tok_buf, (concepts.len(), max_len), device)?;
    Ok((images, tokens, captions))
}

fn print_sim_matrix(title: &str, sim: &Tensor, captions: &[&str]) -> Result<()> {
    let mat: Vec<Vec<f32>> = sim.to_vec2()?;
    println!("\n{title}");
    println!("  (Hang = Anh | Cot = Cau mo ta | Duong cheo chinh cang gan +1.00 cang tot)");
    for (i, row) in mat.iter().enumerate() {
        print!("  Img #{} | ", i + 1);
        for val in row {
            print!("{:>+6.2}  ", val);
        }
        println!("| {}", captions[i]);
    }
    Ok(())
}

fn main() -> Result<()> {
    let device = Device::Cpu;
    let tokenizer = SimpleTokenizer::new();
    let embed_dim = 16;

    println!("================ CLIP-IMAGE-SEARCH (STEP 1: MINI-CLIP) ================");

    let varmap = VarMap::new();
    let vb = VarBuilder::from_varmap(&varmap, DType::F32, &device);
    let model = MiniClip::new(tokenizer.vocab_size(), embed_dim, vb)?;

    let (images, tokens, captions) = build_training_pairs(&tokenizer, &device)?;

    // 1. Xem ma trận Cosine Similarity TRƯỚC khi huấn luyện (ngẫu nhiên, chưa khớp)
    let sim_before = model.similarity_matrix(&images, &tokens)?;
    print_sim_matrix("[TRUOC KHI HUAN LUYEN]", &sim_before, &captions)?;

    // 2. Huấn luyện thật bằng Contrastive Loss (InfoNCE) với AdamW
    let mut optim = AdamW::new(
        varmap.all_vars(),
        ParamsAdamW {
            lr: 0.02,
            ..Default::default()
        },
    )?;

    println!("\n--- HUAN LUYEN CONTRASTIVE LOSS (60 EPOCHS) ---");
    let t0 = Instant::now();
    for epoch in 1..=60 {
        let loss = model.contrastive_loss(&images, &tokens, &device)?;
        optim.backward_step(&loss)?;
        if epoch == 1 || epoch % 15 == 0 || epoch == 60 {
            println!(
                "  Epoch {:>2}/60 | InfoNCE Loss: {:.4}",
                epoch,
                loss.to_scalar::<f32>()?
            );
        }
    }

    // 3. Xem ma trận Cosine Similarity SAU khi huấn luyện (đường chéo chính sáng rực ~ +1.00!)
    let sim_after = model.similarity_matrix(&images, &tokens)?;
    print_sim_matrix("[SAU KHI HUAN LUYEN]", &sim_after, &captions)?;

    // 4. Lưu trọng số Mini-CLIP ra `.safetensors` để Bước 2 nạp lại làm công cụ tìm kiếm ảnh
    varmap.save("mini_clip.safetensors")?;
    println!("\n-----------------------------------------------------------------------");
    println!(
        "[SAVED] Da luu trong so 'mini_clip.safetensors' (thoi gian train: {:.2} ms)",
        t0.elapsed().as_secs_f64() * 1000.0
    );
    println!("=======================================================================");
    Ok(())
}

// 4. Chạy và kiểm chứng trên PowerShell
// cargo run --release

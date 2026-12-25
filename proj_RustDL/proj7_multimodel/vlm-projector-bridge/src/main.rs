use candle_core::{DType, Device, Module, Result, Tensor, D};
use candle_nn::{
    embedding, layer_norm, linear, loss, ops::softmax, AdamW, Embedding, LayerNorm, Linear,
    Optimizer, ParamsAdamW, VarBuilder, VarMap,
};

// ============================================================================
// DỰ ÁN 7.3: VLM PROJECTOR BRIDGE (KIỂU LLaVA - CANDLE)
//
// Làm sao để một LLM thuần văn bản có thể "nhìn" và trả lời câu hỏi về ảnh?
// Kiến trúc LLaVA (Liu et al., 2023) giải quyết cực kỳ gọn bằng 3 khối:
//
//   1. Vision Encoder (ĐÓNG BĂNG): Trích xuất chuỗi đặc trưng ảnh
//        V_feat: [B, N_v, vision_dim]
//   2. Multimodal Projector (CHỈ TRAIN KHỐI NÀY ở Stage 1):
//        MLP 2 lớp (Linear -> GELU -> Linear) dịch V_feat từ không gian ảnh
//        sang đúng không gian embedding của LLM:
//        V_emb:  [B, N_v, llm_dim]
//   3. LLM (ĐÓNG BĂNG):
//      - Nhúng câu hỏi văn bản thành T_emb: [B, N_t, llm_dim]
//      - Ghép nối chuỗi: X = concat([V_emb, T_emb], dim=1) -> [B, N_v + N_t, llm_dim]
//      - Chạy Causal Self-Attention -> dự đoán token câu trả lời ở vị trí cuối!
// ============================================================================

/// 1. Vision Encoder (Đóng băng): Chiếu các patch ảnh thô sang không gian đặc trưng thị giác
struct FrozenVisionEncoder {
    proj: Linear,
}

impl FrozenVisionEncoder {
    fn new(patch_dim: usize, vision_dim: usize, vb: VarBuilder) -> Result<Self> {
        Ok(Self {
            proj: linear(patch_dim, vision_dim, vb.pp("vision_proj"))?,
        })
    }

    /// [B, N_v, patch_dim] -> [B, N_v, vision_dim]
    fn forward(&self, patches: &Tensor) -> Result<Tensor> {
        self.proj.forward(patches)?.gelu()
    }
}

/// 2. Cầu nối LLaVA MLP Projector (KHỐI DUY NHẤT ĐƯỢC HUẤN LUYỆN)
///    Linear(vision_dim -> llm_dim) -> GELU -> Linear(llm_dim -> llm_dim)
struct LlavaMlpProjector {
    fc1: Linear,
    fc2: Linear,
}

impl LlavaMlpProjector {
    fn new(vision_dim: usize, llm_dim: usize, vb: VarBuilder) -> Result<Self> {
        Ok(Self {
            fc1: linear(vision_dim, llm_dim, vb.pp("fc1"))?,
            fc2: linear(llm_dim, llm_dim, vb.pp("fc2"))?,
        })
    }

    /// [B, N_v, vision_dim] -> [B, N_v, llm_dim]
    fn forward(&self, vision_feats: &Tensor) -> Result<Tensor> {
        self.fc2.forward(&self.fc1.forward(vision_feats)?.gelu()?)
    }
}

/// 3. Mini-LLM (Đóng băng): Embedding + 1 tầng Causal Self-Attention + LM Head
struct FrozenMiniLlm {
    tok_emb: Embedding,
    ln1: LayerNorm,
    qkv: Linear,
    out_proj: Linear,
    ln_f: LayerNorm,
    lm_head: Linear,
    n_heads: usize,
    head_dim: usize,
}

impl FrozenMiniLlm {
    fn new(vocab_size: usize, llm_dim: usize, n_heads: usize, vb: VarBuilder) -> Result<Self> {
        assert_eq!(llm_dim % n_heads, 0);
        Ok(Self {
            tok_emb: embedding(vocab_size, llm_dim, vb.pp("tok_emb"))?,
            ln1: layer_norm(llm_dim, 1e-5, vb.pp("ln1"))?,
            qkv: linear(llm_dim, 3 * llm_dim, vb.pp("qkv"))?,
            out_proj: linear(llm_dim, llm_dim, vb.pp("out_proj"))?,
            ln_f: layer_norm(llm_dim, 1e-5, vb.pp("ln_f"))?,
            lm_head: linear(llm_dim, vocab_size, vb.pp("lm_head"))?,
            n_heads,
            head_dim: llm_dim / n_heads,
        })
    }

    fn embed_text(&self, token_ids: &Tensor) -> Result<Tensor> {
        self.tok_emb.forward(token_ids)
    }

    fn causal_mask(seq_len: usize, device: &Device) -> Result<Tensor> {
        let mut mask = vec![0.0f32; seq_len * seq_len];
        for i in 0..seq_len {
            for j in (i + 1)..seq_len {
                mask[i * seq_len + j] = -1e9;
            }
        }
        Tensor::from_vec(mask, (1, 1, seq_len, seq_len), device)
    }

    /// Chạy LLM trực tiếp trên chuỗi embedding đã ghép [Visual Tokens + Text Tokens]
    /// Đầu vào: [B, L, llm_dim] -> Đầu ra: logits [B, L, vocab_size]
    fn forward_embeds(&self, x: &Tensor) -> Result<Tensor> {
        let (b, l, d) = x.dims3()?;
        let h = self.ln1.forward(x)?;
        let qkv = self.qkv.forward(&h)?;

        let q = qkv
            .narrow(2, 0, d)?
            .reshape((b, l, self.n_heads, self.head_dim))?
            .transpose(1, 2)?
            .contiguous()?;
        let k = qkv
            .narrow(2, d, d)?
            .reshape((b, l, self.n_heads, self.head_dim))?
            .transpose(1, 2)?
            .contiguous()?;
        let v = qkv
            .narrow(2, 2 * d, d)?
            .reshape((b, l, self.n_heads, self.head_dim))?
            .transpose(1, 2)?
            .contiguous()?;

        let scale = 1.0 / (self.head_dim as f64).sqrt();
        let scores = (q.matmul(&k.transpose(2, 3)?.contiguous()?)? * scale)?;
        let mask = Self::causal_mask(l, x.device())?;
        let attn = softmax(&scores.broadcast_add(&mask)?, D::Minus1)?;

        let ctx = attn
            .matmul(&v)?
            .transpose(1, 2)?
            .contiguous()?
            .reshape((b, l, d))?;
        let x = (x + self.out_proj.forward(&ctx)?)?;

        self.lm_head.forward(&self.ln_f.forward(&x)?)
    }
}

/// Tạo 3 mẫu ảnh giả lập (mỗi ảnh gồm 4 patch x 16 chiều) tương ứng 3 vật thể khác nhau
fn make_vqa_dataset(device: &Device) -> Result<(Tensor, Tensor, Tensor)> {
    let (batch, n_patches, patch_dim) = (3usize, 4usize, 16usize);
    let mut patches = vec![0.0f32; batch * n_patches * patch_dim];

    for b in 0..batch {
        for p in 0..n_patches {
            for d in 0..patch_dim {
                let idx = (b * n_patches + p) * patch_dim + d;
                // Mỗi vật thể có chữ ký tín hiệu riêng biệt trong không gian patch
                patches[idx] = match b {
                    0 => ((p as f32 + 1.0) * 0.8 + (d as f32) * 0.3).sin(), // Ảnh 0: red_circle
                    1 => ((p as f32 + 1.0) * 1.3 + (d as f32) * 0.5).cos(), // Ảnh 1: blue_square
                    _ => (((p + d) % 4) as f32) * 0.6 - 0.9,                // Ảnh 2: green_triangle
                };
            }
        }
    }

    let img_patches = Tensor::from_vec(patches, (batch, n_patches, patch_dim), device)?;

    // Cùng 1 câu hỏi văn bản cho cả 3 ảnh: [0="what", 1="is", 2="this", 3="?"]
    let prompt_ids = Tensor::new(&[[0u32, 1, 2, 3], [0, 1, 2, 3], [0, 1, 2, 3]], device)?;

    // Nhãn token câu trả lời mong đợi ở vị trí cuối:
    //   4 = "red_circle", 5 = "blue_square", 6 = "green_triangle"
    let answer_targets = Tensor::new(&[4u32, 5, 6], device)?;

    Ok((img_patches, prompt_ids, answer_targets))
}

fn main() -> Result<()> {
    let device = Device::Cpu;
    let vocab = [
        "what",
        "is",
        "this",
        "?",
        "red_circle",
        "blue_square",
        "green_triangle",
    ];
    let (patch_dim, vision_dim, llm_dim, n_heads) = (16, 32, 64, 4);

    // Tách riêng 2 VarMap:
    //   - frozen_varmap: chứa Vision Encoder + LLM (KHÔNG đưa vào Optimizer -> đóng băng 100%)
    //   - proj_varmap:   CHỈ chứa cầu nối LlavaMlpProjector (được huấn luyện)
    let frozen_varmap = VarMap::new();
    let frozen_vb = VarBuilder::from_varmap(&frozen_varmap, DType::F32, &device);
    let vision = FrozenVisionEncoder::new(patch_dim, vision_dim, frozen_vb.pp("vision"))?;
    let llm = FrozenMiniLlm::new(vocab.len(), llm_dim, n_heads, frozen_vb.pp("llm"))?;

    let proj_varmap = VarMap::new();
    let proj_vb = VarBuilder::from_varmap(&proj_varmap, DType::F32, &device);
    let projector = LlavaMlpProjector::new(vision_dim, llm_dim, proj_vb.pp("projector"))?;

    let (img_patches, prompt_ids, answer_targets) = make_vqa_dataset(&device)?;

    // Chỉ tối ưu tham số của Projector!
    let mut opt = AdamW::new(
        proj_varmap.all_vars(),
        ParamsAdamW {
            lr: 0.02,
            ..Default::default()
        },
    )?;

    println!("=== TRAIN VLM PROJECTOR BRIDGE (LLaVA STAGE 1: CHI TRAIN MLP PROJECTOR) ===");
    println!(
        "  Vision ({vision_dim}D) -> Projector -> LLM ({llm_dim}D) | Vision & LLM: DONG BANG\n"
    );

    for step in 1..=80 {
        // 1. Trích xuất đặc trưng ảnh (detach khỏi đồ thị để chắc chắn không tính grad cho Vision)
        let v_feats = vision.forward(&img_patches)?.detach(); // [3, 4, 32]

        // 2. Chiếu sang không gian embedding của LLM qua cầu nối MLP
        let v_embeds = projector.forward(&v_feats)?; // [3, 4, 64]

        // 3. Nhúng câu hỏi văn bản (detach) rồi ghép nối: [Visual Tokens, Text Tokens]
        let t_embeds = llm.embed_text(&prompt_ids)?.detach(); // [3, 4, 64]
        let fused = Tensor::cat(&[&v_embeds, &t_embeds], 1)?; // [3, 8, 64]

        // 4. Đưa chuỗi đa phương thức qua LLM đóng băng và lấy logits ở token cuối cùng (index 7)
        let logits_all = llm.forward_embeds(&fused)?; // [3, 8, vocab]
        let last_idx = fused.dim(1)? - 1;
        let answer_logits = logits_all.narrow(1, last_idx, 1)?.squeeze(1)?; // [3, vocab]

        // 5. Tính Cross-Entropy Loss và chỉ cập nhật cầu nối Projector
        let loss = loss::cross_entropy(&answer_logits, &answer_targets)?;
        opt.backward_step(&loss)?;

        if step == 1 || step % 20 == 0 {
            let acc = answer_logits
                .argmax(D::Minus1)?
                .eq(&answer_targets)?
                .to_dtype(DType::F32)?
                .mean_all()?
                .to_scalar::<f32>()?
                * 100.0;
            println!(
                "  Step {:2}: VQA loss = {:.5} | accuracy = {:5.1}%",
                step,
                loss.to_scalar::<f32>()?,
                acc
            );
        }
    }

    // ========================================================================
    // KIỂM THỬ HỎI ĐÁP TRỰC TIẾP TRÊN ẢNH (VQA INFERENCE)
    // ========================================================================
    println!("\n=== KIEM THU HOI DAP TRUC TIEP TREN ANH (VQA) ===");
    let v_embeds = projector.forward(&vision.forward(&img_patches)?)?;
    let t_embeds = llm.embed_text(&prompt_ids)?;
    let fused = Tensor::cat(&[&v_embeds, &t_embeds], 1)?;
    let logits_all = llm.forward_embeds(&fused)?;
    let last_logits = logits_all.narrow(1, fused.dim(1)? - 1, 1)?.squeeze(1)?;
    let preds: Vec<u32> = last_logits.argmax(D::Minus1)?.to_vec1()?;

    for (i, &pred_id) in preds.iter().enumerate() {
        println!(
            "  Anh #{i} + Prompt \"what is this ?\" -> VLM tra loi: \"{}\"",
            vocab[pred_id as usize]
        );
    }

    Ok(())
}

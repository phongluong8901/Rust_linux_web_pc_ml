use candle_core::{DType, Device, Module, Result, Tensor, D};
use candle_nn::{
    linear_no_bias, ops::softmax, AdamW, Linear, Optimizer, ParamsAdamW, VarBuilder, VarMap,
};

// ============================================================================
// DỰ ÁN 4.1: MULTI-HEAD ATTENTION + RoPE + GQA + CAUSAL MASK (CANDLE)
//
// Đây là trái tim của các LLM hiện đại (Llama 3, Qwen 2.5, Mistral):
//   1. GQA (Grouped-Query Attention):
//      - Thay vì n_kv_heads == n_heads (MHA tốn VRAM cho KV-Cache), ta cho
//        n_kv_heads nhỏ hơn (vd: 8 Q heads chia sẻ 2 KV heads -> repeat 4 lần).
//   2. RoPE (Rotary Positional Embedding):
//      - Không cộng vector vị trí vào embedding như Transformer 2017.
//      - Xoay trực tiếp từng cặp chiều của Q và K theo góc (pos * freq):
//          q'_1 = q_1 * cos - q_2 * sin
//          q'_2 = q_1 * sin + q_2 * cos
//      - Ưu điểm: Giữ nguyên chuẩn (norm) của vector và mã hóa khoảng cách tương đối (m - n).
//   3. Scaled Dot-Product Attention + Causal Mask:
//      - Scores = (Q @ K^T) / sqrt(head_dim) + CausalMask
//      - Out    = Softmax(Scores) @ V
// ============================================================================

/// Bảng tính sẵn sin/cos cho RoPE (precomputed cache)
struct RopeCache {
    cos: Tensor, // [max_seq_len, head_dim / 2]
    sin: Tensor, // [max_seq_len, head_dim / 2]
}

impl RopeCache {
    fn new(max_seq_len: usize, head_dim: usize, theta: f32, device: &Device) -> Result<Self> {
        assert!(
            head_dim % 2 == 0,
            "head_dim phai la so chan de ap dung RoPE"
        );
        let half = head_dim / 2;

        // Tần số góc giảm dần theo cấp số nhân: inv_freq[i] = 1 / theta^(2i / head_dim)
        let inv_freq: Vec<f32> = (0..half)
            .map(|i| 1.0 / theta.powf((2 * i) as f32 / head_dim as f32))
            .collect();

        let mut cos_data = Vec::with_capacity(max_seq_len * half);
        let mut sin_data = Vec::with_capacity(max_seq_len * half);

        for pos in 0..max_seq_len {
            for &freq in &inv_freq {
                let angle = (pos as f32) * freq;
                cos_data.push(angle.cos());
                sin_data.push(angle.sin());
            }
        }

        let cos = Tensor::from_vec(cos_data, (max_seq_len, half), device)?;
        let sin = Tensor::from_vec(sin_data, (max_seq_len, half), device)?;
        Ok(Self { cos, sin })
    }

    /// Áp dụng phép xoay RoPE lên tensor `x` có shape [B, H, L, head_dim]
    fn apply(&self, x: &Tensor) -> Result<Tensor> {
        let (_b, _h, seq_len, head_dim) = x.dims4()?;
        let half = head_dim / 2;

        // Cắt bảng sin/cos theo độ dài chuỗi hiện tại và mở rộng shape -> [1, 1, L, half]
        let cos = self
            .cos
            .narrow(0, 0, seq_len)?
            .reshape((1, 1, seq_len, half))?;
        let sin = self
            .sin
            .narrow(0, 0, seq_len)?
            .reshape((1, 1, seq_len, half))?;

        // Tách nửa đầu (x1) và nửa sau (x2) theo kiểu Llama / GPT-NeoX
        let x1 = x.narrow(3, 0, half)?;
        let x2 = x.narrow(3, half, half)?;

        // Phép xoay 2D: (x1*cos - x2*sin, x1*sin + x2*cos)
        let rot1 = (x1.broadcast_mul(&cos)? - x2.broadcast_mul(&sin)?)?;
        let rot2 = (x1.broadcast_mul(&sin)? + x2.broadcast_mul(&cos)?)?;

        Tensor::cat(&[&rot1, &rot2], 3)
    }
}

/// Lớp Grouped-Query Attention (GQA) tích hợp RoPE và Causal Mask
struct GqaRopeAttention {
    n_heads: usize,
    n_kv_heads: usize,
    head_dim: usize,
    w_q: Linear, // d_model -> n_heads * head_dim
    w_k: Linear, // d_model -> n_kv_heads * head_dim  (nhỏ hơn Q!)
    w_v: Linear, // d_model -> n_kv_heads * head_dim  (nhỏ hơn Q!)
    w_o: Linear, // d_model -> d_model
}

impl GqaRopeAttention {
    fn new(d_model: usize, n_heads: usize, n_kv_heads: usize, vb: VarBuilder) -> Result<Self> {
        assert_eq!(d_model % n_heads, 0, "d_model phai chia het cho n_heads");
        assert_eq!(
            n_heads % n_kv_heads,
            0,
            "n_heads phai chia het cho n_kv_heads"
        );
        let head_dim = d_model / n_heads;

        Ok(Self {
            n_heads,
            n_kv_heads,
            head_dim,
            w_q: linear_no_bias(d_model, n_heads * head_dim, vb.pp("w_q"))?,
            w_k: linear_no_bias(d_model, n_kv_heads * head_dim, vb.pp("w_k"))?,
            w_v: linear_no_bias(d_model, n_kv_heads * head_dim, vb.pp("w_v"))?,
            w_o: linear_no_bias(d_model, d_model, vb.pp("w_o"))?,
        })
    }

    /// Lặp lại các KV head để khớp số lượng Query head:
    ///   [B, n_kv_heads, L, D] -> [B, n_heads, L, D]
    fn repeat_kv(&self, x: Tensor) -> Result<Tensor> {
        let n_rep = self.n_heads / self.n_kv_heads;
        if n_rep == 1 {
            return Ok(x);
        }
        let (b, n_kv, l, d) = x.dims4()?;
        x.unsqueeze(2)?
            .expand((b, n_kv, n_rep, l, d))?
            .contiguous()?
            .reshape((b, self.n_heads, l, d))
    }

    /// Tạo mặt nạ nhân quả (Causal Mask) cỡ [1, 1, L, L]:
    ///   - Vùng j <= i (quá khứ & hiện tại): 0.0
    ///   - Vùng j >  i (tương lai):          -1e9 (sau Softmax sẽ thành 0.0)
    fn causal_mask(seq_len: usize, device: &Device) -> Result<Tensor> {
        let mut mask = vec![0.0f32; seq_len * seq_len];
        for i in 0..seq_len {
            for j in (i + 1)..seq_len {
                mask[i * seq_len + j] = -1e9;
            }
        }
        Tensor::from_vec(mask, (1, 1, seq_len, seq_len), device)
    }

    /// Forward: nhận x [B, L, d_model] -> trả về [B, L, d_model]
    fn forward(&self, x: &Tensor, rope: &RopeCache) -> Result<Tensor> {
        let (b, l, d_model) = x.dims3()?;

        // 1. Chiếu tuyến tính Q, K, V và đổi trục sang [B, Heads, L, head_dim]
        let q = self
            .w_q
            .forward(x)?
            .reshape((b, l, self.n_heads, self.head_dim))?
            .transpose(1, 2)?
            .contiguous()?;
        let k = self
            .w_k
            .forward(x)?
            .reshape((b, l, self.n_kv_heads, self.head_dim))?
            .transpose(1, 2)?
            .contiguous()?;
        let v = self
            .w_v
            .forward(x)?
            .reshape((b, l, self.n_kv_heads, self.head_dim))?
            .transpose(1, 2)?
            .contiguous()?;

        // 2. Xoay vị trí tương đối bằng RoPE cho Q và K (KHÔNG xoay V)
        let q = rope.apply(&q)?;
        let k = rope.apply(&k)?;

        // 3. Mở rộng KV heads theo GQA để khớp số lượng Q heads
        let k = self.repeat_kv(k)?;
        let v = self.repeat_kv(v)?;

        // 4. Scaled Dot-Product Attention: (Q @ K^T) / sqrt(head_dim)
        let scale = 1.0 / (self.head_dim as f64).sqrt();
        let k_t = k.transpose(2, 3)?.contiguous()?;
        let scores = (q.matmul(&k_t)? * scale)?; // [B, n_heads, L, L]

        // 5. Áp Causal Mask + Softmax theo chiều cuối (dim = -1)
        let mask = Self::causal_mask(l, x.device())?;
        let attn_weights = softmax(&scores.broadcast_add(&mask)?, D::Minus1)?;

        // 6. Nhân với V, gộp các head lại thành [B, L, d_model] và chiếu qua W_o
        let context = attn_weights
            .matmul(&v)?
            .transpose(1, 2)?
            .contiguous()?
            .reshape((b, l, d_model))?;

        self.w_o.forward(&context)
    }
}

fn main() -> Result<()> {
    let device = Device::Cpu;
    // Cấu hình GQA giống Llama: 8 Q-heads chia sẻ 2 KV-heads (tỉ lệ 4:1)
    let (batch, seq_len, d_model, n_heads, n_kv_heads) = (2, 16, 64, 8, 2);
    let head_dim = d_model / n_heads;

    let varmap = VarMap::new();
    let vb = VarBuilder::from_varmap(&varmap, DType::F32, &device);
    let attn = GqaRopeAttention::new(d_model, n_heads, n_kv_heads, vb.pp("gqa"))?;
    let rope = RopeCache::new(64, head_dim, 10000.0, &device)?;

    // ========================================================================
    // THÍ NGHIỆM 1: Kiểm chứng Causal Mask (tương lai KHÔNG được ảnh hưởng quá khứ)
    // ========================================================================
    println!("=== 1. KIEM CHUNG CAUSAL MASK (KHONG RO RI TUONG LAI) ===");
    let x1 = Tensor::randn(0f32, 1.0, (1, seq_len, d_model), &device)?;

    // Tạo x2 giống hệt x1 ở 8 token đầu, nhưng thay hoàn toàn 8 token sau bằng nhiễu khác
    let first_half = x1.narrow(1, 0, 8)?;
    let noise_second_half = Tensor::randn(0f32, 5.0, (1, 8, d_model), &device)?;
    let x2 = Tensor::cat(&[&first_half, &noise_second_half], 1)?;

    let out1 = attn.forward(&x1, &rope)?;
    let out2 = attn.forward(&x2, &rope)?;

    // So sánh 8 token đầu của out1 và out2 -> phải giống hệt nhau (diff = 0)
    let diff_past = (out1.narrow(1, 0, 8)? - out2.narrow(1, 0, 8)?)?
        .abs()?
        .max_all()?
        .to_scalar::<f32>()?;
    let diff_future = (out1.narrow(1, 8, 8)? - out2.narrow(1, 8, 8)?)?
        .abs()?
        .max_all()?
        .to_scalar::<f32>()?;

    println!("  Max diff o 8 token dau (qua khu)  = {:.8}", diff_past);
    println!("  Max diff o 8 token sau (tuong lai)= {:.8}", diff_future);
    assert!(
        diff_past < 1e-6,
        "Causal mask bi ro ri thong tin tuong lai!"
    );
    println!("  -> PASS: Causal Mask hoat dong chuan xac!\n");

    // ========================================================================
    // THÍ NGHIỆM 2: Train nhanh GQA + RoPE (kiểm chứng gradient chảy mượt)
    // ========================================================================
    println!("=== 2. TRAIN GQA + RoPE (8 Q-heads / 2 KV-heads, AdamW) ===");
    let x = Tensor::randn(0f32, 1.0, (batch, seq_len, d_model), &device)?;
    let target = Tensor::randn(0f32, 1.0, (batch, seq_len, d_model), &device)?;

    let mut opt = AdamW::new(
        varmap.all_vars(),
        ParamsAdamW {
            lr: 0.01,
            ..Default::default()
        },
    )?;

    for step in 1..=40 {
        let pred = attn.forward(&x, &rope)?;
        let loss = (pred - &target)?.sqr()?.mean_all()?;
        opt.backward_step(&loss)?;

        if step == 1 || step % 10 == 0 {
            println!(
                "  Step {:2}: MSE loss = {:.6}",
                step,
                loss.to_scalar::<f32>()?
            );
        }
    }

    Ok(())
}

// Bước 3: Chạy kiểm chứng
// Bash

// cargo run --release

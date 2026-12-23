use candle_core::{DType, Device, Result, Tensor, D};
use candle_nn::{embedding, linear_no_bias, ops, Embedding, Linear, Module, VarBuilder, VarMap};
use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};
use std::time::Instant;

// =========================================================================
// PHẦN 1: BỘ LẤY MẪU LOGIT (TEMPERATURE -> TOP-K -> TOP-P / NUCLEUS)
// =========================================================================
pub struct LogitSampler {
    pub temperature: f32,
    pub top_k: usize,
    pub top_p: f32,
    rng: StdRng,
}

impl LogitSampler {
    pub fn new(temperature: f32, top_k: usize, top_p: f32, seed: u64) -> Self {
        Self {
            temperature,
            top_k,
            top_p,
            rng: StdRng::seed_from_u64(seed),
        }
    }

    pub fn sample(&mut self, logits: &[f32]) -> u32 {
        // Temperature <= 0: Greedy Decoding (luôn chọn token có logit lớn nhất)
        if self.temperature <= 1e-6 {
            let (best_idx, _) = logits
                .iter()
                .enumerate()
                .max_by(|a, b| a.1.total_cmp(b.1))
                .unwrap_or((0, &0.0));
            return best_idx as u32;
        }

        // 1. Chia logits cho Temperature và tính Softmax ổn định số học
        let scaled: Vec<f32> = logits.iter().map(|&v| v / self.temperature).collect();
        let max_v = scaled.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        let exps: Vec<f32> = scaled.iter().map(|&v| (v - max_v).exp()).collect();
        let sum_exp: f32 = exps.iter().sum();

        let mut probs: Vec<(usize, f32)> = exps
            .into_iter()
            .enumerate()
            .map(|(i, e)| (i, e / sum_exp.max(1e-9)))
            .collect();

        // Sắp xếp giảm dần theo xác suất
        probs.sort_unstable_by(|a, b| b.1.total_cmp(&a.1));

        // 2. Lọc Top-K
        if self.top_k > 0 && self.top_k < probs.len() {
            probs.truncate(self.top_k);
        }

        // 3. Lọc Top-P (Nucleus Sampling): giữ tập nhỏ nhất có tổng xác suất >= top_p
        if self.top_p > 0.0 && self.top_p < 1.0 {
            let mut cum_prob = 0.0f32;
            let mut cutoff = probs.len();
            for (i, &(_, p)) in probs.iter().enumerate() {
                cum_prob += p;
                if cum_prob >= self.top_p {
                    cutoff = i + 1;
                    break;
                }
            }
            probs.truncate(cutoff.max(1));
        }

        // 4. Chuẩn hóa lại xác suất sau khi lọc và bốc ngẫu nhiên theo phân phối
        let total: f32 = probs.iter().map(|&(_, p)| p).sum();
        let mut r: f32 = self.rng.r#gen::<f32>() * total;

        for &(idx, p) in &probs {
            r -= p;
            if r <= 0.0 {
                return idx as u32;
            }
        }
        probs[0].0 as u32
    }
}

// =========================================================================
// PHẦN 2: RMSNORM & SWIGLU FFN (ĐẶC TRƯNG CỦA KIẾN TRÚC LLAMA / QWEN)
// =========================================================================
struct RmsNorm {
    weight: Tensor,
    eps: f64,
}

impl RmsNorm {
    fn new(dim: usize, eps: f64, vb: VarBuilder) -> Result<Self> {
        let weight = vb.get_with_hints((dim,), "weight", candle_nn::Init::Const(1.0))?;
        Ok(Self { weight, eps })
    }

    fn forward(&self, x: &Tensor) -> Result<Tensor> {
        let variance = x.sqr()?.mean_keepdim(D::Minus1)?;
        let x_norm = x.broadcast_div(&(variance + self.eps)?.sqrt()?)?;
        x_norm.broadcast_mul(&self.weight)
    }
}

struct SwiGluMlp {
    gate_proj: Linear,
    up_proj: Linear,
    down_proj: Linear,
}

impl SwiGluMlp {
    fn new(dim: usize, hidden_dim: usize, vb: VarBuilder) -> Result<Self> {
        Ok(Self {
            gate_proj: linear_no_bias(dim, hidden_dim, vb.pp("gate"))?,
            up_proj: linear_no_bias(dim, hidden_dim, vb.pp("up"))?,
            down_proj: linear_no_bias(hidden_dim, dim, vb.pp("down"))?,
        })
    }

    fn forward(&self, x: &Tensor) -> Result<Tensor> {
        // SwiGLU(x) = Down(SiLU(Gate(x)) * Up(x))
        let gate = ops::silu(&self.gate_proj.forward(x)?)?;
        let up = self.up_proj.forward(x)?;
        self.down_proj.forward(&(gate * up)?)
    }
}

// =========================================================================
// PHẦN 3: CAUSAL SELF-ATTENTION VỚI KV-CACHE
// =========================================================================
struct KvCache {
    k: Option<Tensor>, // Shape: [B, n_heads, cached_len, head_dim]
    v: Option<Tensor>,
}

impl KvCache {
    fn new() -> Self {
        Self { k: None, v: None }
    }

    fn append(&mut self, new_k: Tensor, new_v: Tensor) -> Result<(Tensor, Tensor)> {
        let (k, v) = match (&self.k, &self.v) {
            (Some(prev_k), Some(prev_v)) => (
                Tensor::cat(&[prev_k, &new_k], 2)?,
                Tensor::cat(&[prev_v, &new_v], 2)?,
            ),
            _ => (new_k, new_v),
        };
        self.k = Some(k.clone());
        self.v = Some(v.clone());
        Ok((k, v))
    }

    fn seq_len(&self) -> usize {
        self.k.as_ref().and_then(|t| t.dim(2).ok()).unwrap_or(0)
    }
}

struct CausalSelfAttention {
    q_proj: Linear,
    k_proj: Linear,
    v_proj: Linear,
    o_proj: Linear,
    n_heads: usize,
    head_dim: usize,
}

impl CausalSelfAttention {
    fn new(dim: usize, n_heads: usize, vb: VarBuilder) -> Result<Self> {
        Ok(Self {
            q_proj: linear_no_bias(dim, dim, vb.pp("q"))?,
            k_proj: linear_no_bias(dim, dim, vb.pp("k"))?,
            v_proj: linear_no_bias(dim, dim, vb.pp("v"))?,
            o_proj: linear_no_bias(dim, dim, vb.pp("o"))?,
            n_heads,
            head_dim: dim / n_heads,
        })
    }

    fn forward(&self, x: &Tensor, mut cache: Option<&mut KvCache>) -> Result<Tensor> {
        let (b, seq_len, dim) = x.dims3()?;
        let q = self
            .q_proj
            .forward(x)?
            .reshape((b, seq_len, self.n_heads, self.head_dim))?
            .transpose(1, 2)?
            .contiguous()?;
        let k = self
            .k_proj
            .forward(x)?
            .reshape((b, seq_len, self.n_heads, self.head_dim))?
            .transpose(1, 2)?
            .contiguous()?;
        let v = self
            .v_proj
            .forward(x)?
            .reshape((b, seq_len, self.n_heads, self.head_dim))?
            .transpose(1, 2)?
            .contiguous()?;

        // Nếu có KV-Cache: nối K, V mới vào cuối lịch sử đã cache!
        let (k, v) = if let Some(c) = cache.as_deref_mut() {
            c.append(k, v)?
        } else {
            (k, v)
        };

        let total_len = k.dim(2)?;
        let scale = 1.0 / (self.head_dim as f64).sqrt();
        let mut att = (q.matmul(&k.transpose(2, 3)?)? * scale)?;

        // Nếu seq_len > 1 (giai đoạn prefill hoặc không dùng cache): áp dụng Causal Mask
        // để token đứng trước không được "nhìn trộm" token tương lai
        if seq_len > 1 {
            let mut mask = vec![0.0f32; seq_len * total_len];
            let past_len = total_len - seq_len;
            for i in 0..seq_len {
                for j in (past_len + i + 1)..total_len {
                    mask[i * total_len + j] = f32::NEG_INFINITY;
                }
            }
            let mask_tensor = Tensor::from_vec(mask, (1, 1, seq_len, total_len), x.device())?;
            att = att.broadcast_add(&mask_tensor)?;
        }

        let probs = ops::softmax_last_dim(&att)?;
        let out = probs
            .matmul(&v)?
            .transpose(1, 2)?
            .contiguous()?
            .reshape((b, seq_len, dim))?;
        self.o_proj.forward(&out)
    }
}

// =========================================================================
// PHẦN 4: MINI-LLAMA MODEL (EMBEDDING -> LLAMA BLOCK -> LM HEAD)
// =========================================================================
struct MiniLlama {
    tok_emb: Embedding,
    norm1: RmsNorm,
    attn: CausalSelfAttention,
    norm2: RmsNorm,
    mlp: SwiGluMlp,
    final_norm: RmsNorm,
    lm_head: Linear,
}

impl MiniLlama {
    fn new(vocab_size: usize, dim: usize, n_heads: usize, vb: VarBuilder) -> Result<Self> {
        Ok(Self {
            tok_emb: embedding(vocab_size, dim, vb.pp("tok_emb"))?,
            norm1: RmsNorm::new(dim, 1e-5, vb.pp("norm1"))?,
            attn: CausalSelfAttention::new(dim, n_heads, vb.pp("attn"))?,
            norm2: RmsNorm::new(dim, 1e-5, vb.pp("norm2"))?,
            mlp: SwiGluMlp::new(dim, dim * 2, vb.pp("mlp"))?,
            final_norm: RmsNorm::new(dim, 1e-5, vb.pp("final_norm"))?,
            lm_head: linear_no_bias(dim, vocab_size, vb.pp("lm_head"))?,
        })
    }

    fn forward(&self, input_ids: &Tensor, cache: Option<&mut KvCache>) -> Result<Tensor> {
        let mut x = self.tok_emb.forward(input_ids)?;
        let h = self.attn.forward(&self.norm1.forward(&x)?, cache)?;
        x = (x + h)?;
        let m = self.mlp.forward(&self.norm2.forward(&x)?)?;
        x = (x + m)?;
        let x = self.final_norm.forward(&x)?;
        self.lm_head.forward(&x)
    }
}

fn main() -> Result<()> {
    let device = Device::Cpu;
    let vocab_size = 64;
    let dim = 64;
    let n_heads = 4;

    println!("================ CANDLE-LLAMA-CLI (STEP 1: KV-CACHE & SAMPLER) ================");

    let varmap = VarMap::new();
    let vb = VarBuilder::from_varmap(&varmap, DType::F32, &device);
    let model = MiniLlama::new(vocab_size, dim, n_heads, vb)?;

    // Chuỗi prompt ban đầu gồm 8 token
    let prompt: Vec<u32> = vec![1, 5, 12, 7, 23, 3, 19, 8];
    let gen_steps = 30;

    // ---------------------------------------------------------------------
    // TEST 1: CHẠY KHÔNG CÓ KV-CACHE (TÍNH LẠI TOÀN BỘ CHUỖI Ở MỖI BƯỚC)
    // ---------------------------------------------------------------------
    let mut seq_no_cache = prompt.clone();
    let mut sampler_a = LogitSampler::new(0.8, 10, 0.9, 42);
    let t_no_cache = Instant::now();
    let mut last_logits_no_cache = Vec::new();

    for _ in 0..gen_steps {
        let input = Tensor::from_slice(&seq_no_cache, (1, seq_no_cache.len()), &device)?;
        let logits = model.forward(&input, None)?;
        let last = logits
            .get(0)?
            .get(seq_no_cache.len() - 1)?
            .to_vec1::<f32>()?;
        let next_tok = sampler_a.sample(&last);
        seq_no_cache.push(next_tok);
        last_logits_no_cache = last;
    }
    let ms_no_cache = t_no_cache.elapsed().as_secs_f64() * 1000.0;

    // ---------------------------------------------------------------------
    // TEST 2: CHẠY CÓ KV-CACHE (PREFILL 1 LẦN -> DECODE TỪNG TOKEN MỘT)
    // ---------------------------------------------------------------------
    let mut cache = KvCache::new();
    let mut seq_with_cache = prompt.clone();
    let mut sampler_b = LogitSampler::new(0.8, 10, 0.9, 42); // Cùng seed = 42
    let t_cache = Instant::now();

    // Pha 1: Prefill toàn bộ prompt ban đầu
    let prompt_tensor = Tensor::from_slice(&prompt, (1, prompt.len()), &device)?;
    let logits = model.forward(&prompt_tensor, Some(&mut cache))?;
    let mut last_logits_cache = logits.get(0)?.get(prompt.len() - 1)?.to_vec1::<f32>()?;
    let mut next_tok = sampler_b.sample(&last_logits_cache);
    seq_with_cache.push(next_tok);

    // Pha 2: Decode — mỗi bước chỉ đưa vào ĐÚNG 1 TOKEN MỚI!
    for _ in 1..gen_steps {
        let step_input = Tensor::from_slice(&[next_tok], (1, 1), &device)?;
        let logits = model.forward(&step_input, Some(&mut cache))?;
        last_logits_cache = logits.get(0)?.get(0)?.to_vec1::<f32>()?;
        next_tok = sampler_b.sample(&last_logits_cache);
        seq_with_cache.push(next_tok);
    }
    let ms_cache = t_cache.elapsed().as_secs_f64() * 1000.0;

    // ---------------------------------------------------------------------
    // KIỂM CHỨNG TOÁN HỌC: KV-CACHE PHẢI CHO KẾT QUẢ GIỐNG HỆT 100%!
    // ---------------------------------------------------------------------
    let max_diff = last_logits_no_cache
        .iter()
        .zip(last_logits_cache.iter())
        .map(|(a, b)| (a - b).abs())
        .fold(0.0f32, f32::max);

    println!(
        "[NO KV-CACHE]   Sinh {} tokens trong {:>6.2} ms",
        gen_steps, ms_no_cache
    );
    println!(
        "[WITH KV-CACHE] Sinh {} tokens trong {:>6.2} ms (Nhanh hon {:.2}x | Cache len = {})",
        gen_steps,
        ms_cache,
        ms_no_cache / ms_cache.max(0.001),
        cache.seq_len()
    );
    println!(
        "[VERIFY] Sai so logit lon nhat: {:.6} | Chuoi token khop 100%: {}",
        max_diff,
        if seq_no_cache == seq_with_cache {
            "OK"
        } else {
            "FAIL"
        }
    );
    println!("===============================================================================");
    Ok(())
}

// 4. Chạy và kiểm chứng trên PowerShell
// cargo run --release

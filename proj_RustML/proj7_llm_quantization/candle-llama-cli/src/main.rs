// Sang Bước 2 (bước cuối của candle-llama-cli): tích hợp candle-transformers để nạp trực tiếp file .gguf thật (LLaMA / Qwen / Mistral lượng tử hóa Q4_0, Q4_K_M, Q8_0...) và dựng Chat CLI xuất token theo thời gian thực (streaming), đo TTFT (Time To First Token) và tốc độ tokens/giây.

// Code dưới đây hỗ trợ 2 chế độ tự động:

// Chế độ GGUF thật: Khi bạn truyền đường dẫn file .gguf (cargo run --release -- model.gguf), chương trình đọc thẳng bảng từ vựng từ metadata tokenizer.ggml.tokens trong file GGUF và nạp trọng số qua candle_transformers::models::quantized_llama::ModelWeights.
// Chế độ Demo cục bộ: Khi chạy không truyền tham số (cargo run --release), chương trình dùng ngay MiniLlama + KV-Cache ở Bước 1 để bạn test giao diện Chat CLI streaming và bộ lấy mẫu (Temperature, Top-K, Top-P) ngay lập tức.

use candle_core::quantized::gguf_file;
use candle_core::{DType, Device, Result, Tensor, D};
use candle_nn::{embedding, linear_no_bias, ops, Embedding, Linear, Module, VarBuilder, VarMap};
use candle_transformers::models::quantized_llama::ModelWeights;
use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};
use std::collections::HashMap;
use std::fs::File;
use std::io::{self, Write};
use std::path::Path;
use std::time::Instant;

// =========================================================================
// PHẦN 1: BỘ LẤY MẪU LOGIT (TEMPERATURE + TOP-K + TOP-P)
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
        if self.temperature <= 1e-6 {
            let (best_idx, _) = logits
                .iter()
                .enumerate()
                .max_by(|a, b| a.1.total_cmp(b.1))
                .unwrap_or((0, &0.0));
            return best_idx as u32;
        }

        let scaled: Vec<f32> = logits.iter().map(|&v| v / self.temperature).collect();
        let max_v = scaled.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        let exps: Vec<f32> = scaled.iter().map(|&v| (v - max_v).exp()).collect();
        let sum_exp: f32 = exps.iter().sum();

        let mut probs: Vec<(usize, f32)> = exps
            .into_iter()
            .enumerate()
            .map(|(i, e)| (i, e / sum_exp.max(1e-9)))
            .collect();

        probs.sort_unstable_by(|a, b| b.1.total_cmp(&a.1));

        if self.top_k > 0 && self.top_k < probs.len() {
            probs.truncate(self.top_k);
        }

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
// PHẦN 2: MINI-LLAMA FALLBACK (DÙNG KHI CHƯA TRUYỀN FILE .GGUF THẬT)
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
        let var = x.sqr()?.mean_keepdim(D::Minus1)?;
        x.broadcast_div(&(var + self.eps)?.sqrt()?)?
            .broadcast_mul(&self.weight)
    }
}

struct SwiGluMlp {
    gate: Linear,
    up: Linear,
    down: Linear,
}
impl SwiGluMlp {
    fn new(dim: usize, hidden: usize, vb: VarBuilder) -> Result<Self> {
        Ok(Self {
            gate: linear_no_bias(dim, hidden, vb.pp("gate"))?,
            up: linear_no_bias(dim, hidden, vb.pp("up"))?,
            down: linear_no_bias(hidden, dim, vb.pp("down"))?,
        })
    }
    fn forward(&self, x: &Tensor) -> Result<Tensor> {
        let g = ops::silu(&self.gate.forward(x)?)?;
        self.down.forward(&(g * self.up.forward(x)?)?)
    }
}

struct KvCache {
    k: Option<Tensor>,
    v: Option<Tensor>,
}
impl KvCache {
    fn new() -> Self {
        Self { k: None, v: None }
    }
    fn clear(&mut self) {
        self.k = None;
        self.v = None;
    }
    fn append(&mut self, nk: Tensor, nv: Tensor) -> Result<(Tensor, Tensor)> {
        let (k, v) = match (&self.k, &self.v) {
            (Some(pk), Some(pv)) => (Tensor::cat(&[pk, &nk], 2)?, Tensor::cat(&[pv, &nv], 2)?),
            _ => (nk, nv),
        };
        self.k = Some(k.clone());
        self.v = Some(v.clone());
        Ok((k, v))
    }
}

struct MiniLlama {
    tok_emb: Embedding,
    norm1: RmsNorm,
    q: Linear,
    k: Linear,
    v: Linear,
    o: Linear,
    norm2: RmsNorm,
    mlp: SwiGluMlp,
    final_norm: RmsNorm,
    lm_head: Linear,
    n_heads: usize,
    head_dim: usize,
}

impl MiniLlama {
    fn new(vocab_size: usize, dim: usize, n_heads: usize, vb: VarBuilder) -> Result<Self> {
        Ok(Self {
            tok_emb: embedding(vocab_size, dim, vb.pp("tok_emb"))?,
            norm1: RmsNorm::new(dim, 1e-5, vb.pp("norm1"))?,
            q: linear_no_bias(dim, dim, vb.pp("q"))?,
            k: linear_no_bias(dim, dim, vb.pp("k"))?,
            v: linear_no_bias(dim, dim, vb.pp("v"))?,
            o: linear_no_bias(dim, dim, vb.pp("o"))?,
            norm2: RmsNorm::new(dim, 1e-5, vb.pp("norm2"))?,
            mlp: SwiGluMlp::new(dim, dim * 2, vb.pp("mlp"))?,
            final_norm: RmsNorm::new(dim, 1e-5, vb.pp("final_norm"))?,
            lm_head: linear_no_bias(dim, vocab_size, vb.pp("lm_head"))?,
            n_heads,
            head_dim: dim / n_heads,
        })
    }

    fn forward(&self, input_ids: &Tensor, cache: &mut KvCache) -> Result<Tensor> {
        let mut x = self.tok_emb.forward(input_ids)?;
        let (b, seq_len, dim) = x.dims3()?;
        let xn = self.norm1.forward(&x)?;

        let q = self
            .q
            .forward(&xn)?
            .reshape((b, seq_len, self.n_heads, self.head_dim))?
            .transpose(1, 2)?
            .contiguous()?;
        let k = self
            .k
            .forward(&xn)?
            .reshape((b, seq_len, self.n_heads, self.head_dim))?
            .transpose(1, 2)?
            .contiguous()?;
        let v = self
            .v
            .forward(&xn)?
            .reshape((b, seq_len, self.n_heads, self.head_dim))?
            .transpose(1, 2)?
            .contiguous()?;

        let (k, v) = cache.append(k, v)?;
        let total_len = k.dim(2)?;
        let mut att = (q.matmul(&k.transpose(2, 3)?)? / (self.head_dim as f64).sqrt())?;

        if seq_len > 1 {
            let mut mask = vec![0.0f32; seq_len * total_len];
            let past = total_len - seq_len;
            for i in 0..seq_len {
                for j in (past + i + 1)..total_len {
                    mask[i * total_len + j] = f32::NEG_INFINITY;
                }
            }
            att = att.broadcast_add(&Tensor::from_vec(
                mask,
                (1, 1, seq_len, total_len),
                x.device(),
            )?)?;
        }

        let h = self.o.forward(
            &ops::softmax_last_dim(&att)?
                .matmul(&v)?
                .transpose(1, 2)?
                .contiguous()?
                .reshape((b, seq_len, dim))?,
        )?;
        x = (x + h)?;
        let m = self.mlp.forward(&self.norm2.forward(&x)?)?;
        x = (x + m)?;
        let last = self.final_norm.forward(&x)?.get(0)?.get(seq_len - 1)?;
        self.lm_head.forward(&last.unsqueeze(0)?)
    }
}

// =========================================================================
// PHẦN 3: [M] CHẠY CHAT CLI STREAMING VỚI MODEL GGUF THẬT (`candle-transformers`)
// =========================================================================
fn run_real_gguf_cli(
    model_path: &str,
    device: &Device,
) -> std::result::Result<(), Box<dyn std::error::Error>> {
    println!("[GGUF] Dang nap model that tu '{model_path}'...");
    let t_load = Instant::now();
    let mut file = File::open(model_path)?;
    let content = gguf_file::Content::read(&mut file)?;

    // Đọc bảng từ vựng trực tiếp từ metadata của file GGUF (không cần file tokenizer ngoài)
    let vocab: Vec<String> = match content.metadata.get("tokenizer.ggml.tokens") {
        Some(gguf_file::Value::Array(arr)) => arr
            .iter()
            .map(|v| match v {
                gguf_file::Value::String(s) => s.replace('▁', " ").replace('Ġ', " "),
                _ => String::new(),
            })
            .collect(),
        _ => return Err("Khong tim thay 'tokenizer.ggml.tokens' trong GGUF metadata".into()),
    };

    let eos_token = content
        .metadata
        .get("tokenizer.ggml.eos_token_id")
        .and_then(|v| v.to_u32().ok())
        .unwrap_or(2);

    let mut word_to_id: HashMap<String, u32> = HashMap::with_capacity(vocab.len());
    for (i, tok) in vocab.iter().enumerate() {
        word_to_id
            .entry(tok.trim().to_lowercase())
            .or_insert(i as u32);
    }

    let mut model = ModelWeights::from_gguf(content, &mut file, device)?;
    println!(
        "[READY] Nap xong GGUF ({} tokens vocab) trong {:.2} s!",
        vocab.len(),
        t_load.elapsed().as_secs_f64()
    );

    let mut sampler = LogitSampler::new(0.7, 40, 0.9, 42);
    let stdin = io::stdin();

    loop {
        print!("\nYou > ");
        io::stdout().flush()?;
        let mut prompt = String::new();
        if stdin.read_line(&mut prompt)? == 0 {
            break;
        }
        let prompt = prompt.trim();
        if prompt.is_empty() || prompt.eq_ignore_ascii_case("exit") {
            break;
        }

        // Mã hóa đơn giản câu prompt thành token IDs
        let mut prompt_ids: Vec<u32> = vec![1]; // BOS
        for w in prompt.split_whitespace() {
            if let Some(&id) = word_to_id.get(&w.to_lowercase()) {
                prompt_ids.push(id);
            }
        }

        print!("AI  > ");
        io::stdout().flush()?;

        let t_start = Instant::now();
        // Pha 1: Prefill
        let input = Tensor::new(prompt_ids.as_slice(), device)?.unsqueeze(0)?;
        let logits = model.forward(&input, 0)?.squeeze(0)?.to_vec1::<f32>()?;
        let mut next_tok = sampler.sample(&logits);
        let ttft_ms = t_start.elapsed().as_secs_f64() * 1000.0;

        // Pha 2: Streaming Decode từng token (tối đa 40 tokens)
        let mut index_pos = prompt_ids.len();
        let mut generated = 0usize;
        let max_new_tokens = 40;

        for _ in 0..max_new_tokens {
            if next_tok == eos_token {
                break;
            }
            if let Some(piece) = vocab.get(next_tok as usize) {
                print!("{piece}");
                io::stdout().flush()?;
            }
            generated += 1;

            let step_in = Tensor::new(&[next_tok], device)?.unsqueeze(0)?;
            let logits = model
                .forward(&step_in, index_pos)?
                .squeeze(0)?
                .to_vec1::<f32>()?;
            next_tok = sampler.sample(&logits);
            index_pos += 1;
        }

        let total_sec = t_start.elapsed().as_secs_f64();
        println!(
            "\n  [Stats: {} tokens | TTFT: {:.1} ms | Speed: {:.1} tok/s]",
            generated,
            ttft_ms,
            generated as f64 / total_sec.max(1e-6)
        );
    }
    Ok(())
}

// =========================================================================
// PHẦN 4: [M] CHẾ ĐỘ DEMO STREAMING CLI VỚI MINI-LLAMA (KHÔNG CẦN TẢI FILE)
// =========================================================================
fn run_demo_cli(device: &Device) -> std::result::Result<(), Box<dyn std::error::Error>> {
    let vocab = [
        "<bos>",
        "Rust",
        "is",
        "fast",
        "safe",
        "zero-copy",
        "KV-Cache",
        "makes",
        "LLM",
        "inference",
        "smooth",
        "with",
        "Candle",
        "and",
        "GGUF",
        "quantization",
        "on",
        "CPU.",
    ];
    let varmap = VarMap::new();
    let vb = VarBuilder::from_varmap(&varmap, DType::F32, device);
    let model = MiniLlama::new(vocab.len(), 64, 4, vb)?;
    let mut cache = KvCache::new();
    let mut sampler = LogitSampler::new(0.8, 8, 0.9, 2026);

    println!(
        "[DEMO MODE] Chua truyen file .gguf -> Chay MiniLlama Streaming CLI (go 'exit' de thoat)."
    );
    println!("            (De chay model that: cargo run --release -- path/to/model.gguf)");

    let stdin = io::stdin();
    loop {
        print!("\nYou > ");
        io::stdout().flush()?;
        let mut line = String::new();
        if stdin.read_line(&mut line)? == 0 {
            break;
        }
        let line = line.trim();
        if line.is_empty() || line.eq_ignore_ascii_case("exit") {
            break;
        }

        cache.clear();
        let prompt_ids: Vec<u32> = (0..line.split_whitespace().count().clamp(1, 6))
            .map(|i| ((i + line.len()) % vocab.len()) as u32)
            .collect();

        print!("AI  > ");
        io::stdout().flush()?;

        let t0 = Instant::now();
        let prompt_tensor = Tensor::from_slice(&prompt_ids, (1, prompt_ids.len()), device)?;
        let logits = model
            .forward(&prompt_tensor, &mut cache)?
            .squeeze(0)?
            .to_vec1::<f32>()?;
        let mut next_tok = sampler.sample(&logits);
        let ttft_ms = t0.elapsed().as_secs_f64() * 1000.0;

        let max_new = 16;
        for _ in 0..max_new {
            print!("{} ", vocab[next_tok as usize]);
            io::stdout().flush()?;

            let step_in = Tensor::from_slice(&[next_tok], (1, 1), device)?;
            let logits = model
                .forward(&step_in, &mut cache)?
                .squeeze(0)?
                .to_vec1::<f32>()?;
            next_tok = sampler.sample(&logits);
        }

        let total_s = t0.elapsed().as_secs_f64();
        println!(
            "\n  [Stats: {} tokens | TTFT: {:.2} ms | Speed: {:.0} tok/s | Temp=0.8 TopK=8 TopP=0.9]",
            max_new,
            ttft_ms,
            max_new as f64 / total_s.max(1e-6)
        );
    }
    Ok(())
}

fn main() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let device = Device::Cpu;
    println!("================ CANDLE-LLAMA-CLI (STEP 2: STREAMING CHAT) ================");

    if let Some(gguf_path) = std::env::args().nth(1) {
        if Path::new(&gguf_path).exists() {
            run_real_gguf_cli(&gguf_path, &device)?;
        } else {
            eprintln!("[LOI] Khong tim thay file GGUF: '{gguf_path}'");
        }
    } else {
        run_demo_cli(&device)?;
    }

    println!("===========================================================================");
    Ok(())
}

// 3. Chạy và kiểm chứng trên PowerShell
// # Chạy chế độ Demo Streaming CLI ngay lập tức:
// cargo run --release

// # Hoặc nạp trực tiếp file .gguf thật (LLaMA / Qwen / Mistral):
// # cargo run --release -- "C:\path\to\qwen2.5-1.5b-q4_k_m.gguf"

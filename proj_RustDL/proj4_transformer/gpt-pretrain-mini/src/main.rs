use std::collections::HashMap;

use burn::backend::{Autodiff, NdArray};
use burn::nn::loss::CrossEntropyLossConfig;
use burn::nn::{
    Embedding, EmbeddingConfig, Gelu, LayerNorm, LayerNormConfig, Linear, LinearConfig,
};
use burn::optim::{AdamConfig, GradientsParams, Optimizer};
use burn::prelude::*;
use burn::tensor::activation::softmax;
use burn::tensor::TensorData;

// ============================================================================
// DỰ ÁN 4.2: GPT-PRETRAIN-MINI (BURN)
//
// Mục tiêu của Pre-training (Next-Token Prediction):
//   - Cho chuỗi đầu vào x = [t_0, t_1, ..., t_{T-1}]
//   - Dự đoán chuỗi dịch phải 1 bước y = [t_1, t_2, ..., t_T]
//   - Hàm mất mát: Cross-Entropy giữa phân phối logits dự đoán và token thật.
//
// Kiến trúc GPT (Pre-LayerNorm Decoder-only Transformer):
//   Input IDs -> TokenEmb + PosEmb
//             -> N x [ LN -> Causal Self-Attention -> +Residual -> LN -> MLP -> +Residual ]
//             -> Final LN -> LM Head (Linear -> vocab_size)
// ============================================================================

/// Tokenizer mức ký tự (Character-level) đơn giản để chạy trực tiếp không cần file ngoài
struct CharTokenizer {
    stoi: HashMap<char, usize>,
    itos: Vec<char>,
}

impl CharTokenizer {
    fn from_text(text: &str) -> Self {
        let mut chars: Vec<char> = text.chars().collect();
        chars.sort_unstable();
        chars.dedup();
        let stoi = chars.iter().enumerate().map(|(i, &c)| (c, i)).collect();
        Self { stoi, itos: chars }
    }

    fn vocab_size(&self) -> usize {
        self.itos.len()
    }

    fn encode(&self, text: &str) -> Vec<usize> {
        text.chars()
            .filter_map(|c| self.stoi.get(&c).copied())
            .collect()
    }

    fn decode(&self, ids: &[usize]) -> String {
        ids.iter()
            .filter_map(|&i| self.itos.get(i).copied())
            .collect()
    }
}

/// Lớp Causal Multi-Head Self-Attention
#[derive(Module, Debug)]
struct CausalSelfAttention<B: Backend> {
    qkv_proj: Linear<B>, // Tính gộp Q, K, V trong 1 phép nhân ma trận (d_model -> 3 * d_model)
    out_proj: Linear<B>,
    n_heads: usize,
    head_dim: usize,
}

impl<B: Backend> CausalSelfAttention<B> {
    fn new(d_model: usize, n_heads: usize, device: &B::Device) -> Self {
        assert_eq!(d_model % n_heads, 0);
        Self {
            qkv_proj: LinearConfig::new(d_model, 3 * d_model).init(device),
            out_proj: LinearConfig::new(d_model, d_model).init(device),
            n_heads,
            head_dim: d_model / n_heads,
        }
    }

    fn forward(&self, x: Tensor<B, 3>) -> Tensor<B, 3> {
        let [b, t, c] = x.dims();
        let device = x.device();

        // 1. Chiếu Q, K, V rồi tách ra 3 tensor [B, T, C]
        let qkv = self.qkv_proj.forward(x);
        let q = qkv.clone().slice([0..b, 0..t, 0..c]);
        let k = qkv.clone().slice([0..b, 0..t, c..(2 * c)]);
        let v = qkv.slice([0..b, 0..t, (2 * c)..(3 * c)]);

        // 2. Đổi shape sang [B, n_heads, T, head_dim]
        let q = q
            .reshape([b, t, self.n_heads, self.head_dim])
            .swap_dims(1, 2);
        let k = k
            .reshape([b, t, self.n_heads, self.head_dim])
            .swap_dims(1, 2);
        let v = v
            .reshape([b, t, self.n_heads, self.head_dim])
            .swap_dims(1, 2);

        // 3. Scaled Dot-Product Attention: (Q @ K^T) / sqrt(head_dim)
        let scale = 1.0 / (self.head_dim as f32).sqrt();
        let scores = q.matmul(k.swap_dims(2, 3)) * scale; // [B, n_heads, T, T]

        // 4. Cộng Causal Mask (che các vị trí tương lai j > i bằng -1e9)
        let mut mask_vec = vec![0.0f32; t * t];
        for i in 0..t {
            for j in (i + 1)..t {
                mask_vec[i * t + j] = -1e9;
            }
        }
        let mask = Tensor::<B, 4>::from_data(TensorData::new(mask_vec, [1, 1, t, t]), &device);
        let attn = softmax(scores + mask, 3);

        // 5. Nhân với V, ghép lại các head thành [B, T, C] rồi chiếu qua out_proj
        let out = attn.matmul(v).swap_dims(1, 2).reshape([b, t, c]);
        self.out_proj.forward(out)
    }
}

/// Khối Transformer chuẩn GPT: Pre-LN Attention + Pre-LN Feed-Forward (MLP)
#[derive(Module, Debug)]
struct TransformerBlock<B: Backend> {
    ln1: LayerNorm<B>,
    attn: CausalSelfAttention<B>,
    ln2: LayerNorm<B>,
    fc1: Linear<B>,
    gelu: Gelu,
    fc2: Linear<B>,
}

impl<B: Backend> TransformerBlock<B> {
    fn new(d_model: usize, n_heads: usize, device: &B::Device) -> Self {
        Self {
            ln1: LayerNormConfig::new(d_model).init(device),
            attn: CausalSelfAttention::new(d_model, n_heads, device),
            ln2: LayerNormConfig::new(d_model).init(device),
            fc1: LinearConfig::new(d_model, 4 * d_model).init(device),
            gelu: Gelu::new(),
            fc2: LinearConfig::new(4 * d_model, d_model).init(device),
        }
    }

    fn forward(&self, x: Tensor<B, 3>) -> Tensor<B, 3> {
        // Nhánh 1: Self-Attention + Residual
        let x = x.clone() + self.attn.forward(self.ln1.forward(x));
        // Nhánh 2: MLP (d_model -> 4*d_model -> d_model) + Residual
        let mlp_out = self.fc2.forward(
            self.gelu
                .forward(self.fc1.forward(self.ln2.forward(x.clone()))),
        );
        x + mlp_out
    }
}

/// Mô hình MiniGPT hoàn chỉnh
#[derive(Module, Debug)]
struct MiniGpt<B: Backend> {
    tok_emb: Embedding<B>,
    pos_emb: Embedding<B>,
    blocks: Vec<TransformerBlock<B>>,
    ln_f: LayerNorm<B>,
    lm_head: Linear<B>,
    block_size: usize,
}

impl<B: Backend> MiniGpt<B> {
    fn new(
        vocab_size: usize,
        d_model: usize,
        n_heads: usize,
        n_layers: usize,
        block_size: usize,
        device: &B::Device,
    ) -> Self {
        let blocks = (0..n_layers)
            .map(|_| TransformerBlock::new(d_model, n_heads, device))
            .collect();
        Self {
            tok_emb: EmbeddingConfig::new(vocab_size, d_model).init(device),
            pos_emb: EmbeddingConfig::new(block_size, d_model).init(device),
            blocks,
            ln_f: LayerNormConfig::new(d_model).init(device),
            lm_head: LinearConfig::new(d_model, vocab_size).init(device),
            block_size,
        }
    }

    /// Forward: nhận `idx` [B, T] -> trả về `logits` [B, T, vocab_size]
    fn forward(&self, idx: Tensor<B, 2, Int>) -> Tensor<B, 3> {
        let [_b, t] = idx.dims();
        let device = idx.device();

        // Tạo chỉ số vị trí [0, 1, ..., t-1]
        let pos_ids: Vec<i64> = (0..t as i64).collect();
        let pos = Tensor::<B, 2, Int>::from_data(TensorData::new(pos_ids, [1, t]), &device);

        // Cộng Token Embedding + Positional Embedding
        let mut x = self.tok_emb.forward(idx) + self.pos_emb.forward(pos);
        for block in &self.blocks {
            x = block.forward(x);
        }
        self.lm_head.forward(self.ln_f.forward(x))
    }

    /// Sinh văn bản tự hồi quy (Autoregressive Greedy Decoding)
    fn generate(
        &self,
        prompt_ids: &[usize],
        max_new_tokens: usize,
        device: &B::Device,
    ) -> Vec<usize> {
        let mut ids = prompt_ids.to_vec();

        for _ in 0..max_new_tokens {
            // Chỉ giữ tối đa `block_size` token gần nhất làm ngữ cảnh
            let start = ids.len().saturating_sub(self.block_size);
            let ctx: Vec<i64> = ids[start..].iter().map(|&v| v as i64).collect();
            let t = ctx.len();

            let x = Tensor::<B, 2, Int>::from_data(TensorData::new(ctx, [1, t]), device);
            let logits = self.forward(x); // [1, t, vocab_size]

            // Lấy logits ở vị trí token cuối cùng (t - 1) để chọn ký tự tiếp theo
            let vocab_size = logits.dims()[2];
            let last_logits: Vec<f32> = logits
                .slice([0..1, (t - 1)..t, 0..vocab_size])
                .into_data()
                .to_vec()
                .unwrap();

            let next_id = last_logits
                .iter()
                .enumerate()
                .max_by(|a, b| a.1.partial_cmp(b.1).unwrap())
                .map(|(i, _)| i)
                .unwrap_or(0);

            ids.push(next_id);
        }
        ids
    }
}

/// Cắt các cặp (input, target) dịch nhau 1 ký tự từ tập dữ liệu
fn make_batch<B: Backend>(
    tokens: &[usize],
    batch_size: usize,
    block_size: usize,
    step: usize,
    device: &B::Device,
) -> (Tensor<B, 2, Int>, Tensor<B, 2, Int>) {
    let max_start = tokens.len() - block_size - 1;
    let mut x_data = Vec::with_capacity(batch_size * block_size);
    let mut y_data = Vec::with_capacity(batch_size * block_size);

    for b in 0..batch_size {
        // Chọn vị trí trượt giả ngẫu nhiên nhưng tái lập được
        let start = (step * 17 + b * 23) % max_start;
        for i in 0..block_size {
            x_data.push(tokens[start + i] as i64);
            y_data.push(tokens[start + i + 1] as i64);
        }
    }

    let x = Tensor::from_data(TensorData::new(x_data, [batch_size, block_size]), device);
    let y = Tensor::from_data(TensorData::new(y_data, [batch_size, block_size]), device);
    (x, y)
}

fn main() {
    type MyBackend = Autodiff<NdArray<f32>>;
    let device = Default::default();

    // Tập văn bản huấn luyện (mã nguồn Rust thuần)
    let corpus = "\
fn add(a: i32, b: i32) -> i32 { a + b }
fn sub(a: i32, b: i32) -> i32 { a - b }
fn mul(a: i32, b: i32) -> i32 { a * b }
fn main() {
    let x = add(10, 20);
    let y = mul(x, 2);
    println!(\"result = {}\", y);
}
";
    let tokenizer = CharTokenizer::from_text(corpus);
    let tokens = tokenizer.encode(corpus);
    let vocab_size = tokenizer.vocab_size();

    let (d_model, n_heads, n_layers, block_size, batch_size) = (64, 4, 2, 32, 8);
    let mut model =
        MiniGpt::<MyBackend>::new(vocab_size, d_model, n_heads, n_layers, block_size, &device);
    let mut optim = AdamConfig::new().init();
    let ce_loss = CrossEntropyLossConfig::new().init(&device);

    let prompt = "fn ";
    let prompt_ids = tokenizer.encode(prompt);

    println!(
        "=== PRE-TRAIN MINI GPT (vocab={vocab_size}, d_model={d_model}, layers={n_layers}) ==="
    );

    // Sinh thử trước khi học (Step 0 -> ký tự ngẫu nhiên)
    let sample0 = tokenizer.decode(&model.generate(&prompt_ids, 40, &device));
    println!("\n[Step   0 | Truoc khi hoc]\n{}\n", sample0);

    for step in 1..=150 {
        let (x, y) = make_batch::<MyBackend>(&tokens, batch_size, block_size, step, &device);
        let logits = model.forward(x); // [B, T, V]

        // Gộp chiều [B, T] thành [B * T] để đưa vào CrossEntropyLoss
        let logits_2d = logits.reshape([batch_size * block_size, vocab_size]);
        let targets_1d = y.reshape([batch_size * block_size]);
        let loss = ce_loss.forward(logits_2d, targets_1d);

        let grads = GradientsParams::from_grads(loss.backward(), &model);
        model = optim.step(0.01, model, grads);

        if step == 1 || step == 60 || step == 150 {
            println!(
                "Step {:3}: cross_entropy_loss = {:.5}",
                step,
                loss.into_scalar()
            );
            if step == 60 || step == 150 {
                let gen = tokenizer.decode(&model.generate(&prompt_ids, 45, &device));
                println!(
                    "[Step {:3} | Sinh chu tu prompt \"{}\"]\n{}\n",
                    step, prompt, gen
                );
            }
        }
    }
}

// Bước 3: Chạy kiểm chứng
// Bash

// cargo run --release
// Bạn sẽ thấy rõ 3 giai đoạn: ở Step 0 nó sinh chuỗi ký tự vô nghĩa, sang Step 60 bắt đầu ghép được tên hàm, và tới Step 150 loss tụt sát 0.0x rồi tự sinh ra đúng cú pháp hàm Rust fn add(a: i32, b: i32) -> i32 { ... }!

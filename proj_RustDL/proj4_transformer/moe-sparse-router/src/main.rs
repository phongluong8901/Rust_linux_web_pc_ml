use candle_core::{DType, Device, Module, Result, Tensor, D};
use candle_nn::{
    linear_no_bias,
    ops::{silu, softmax},
    AdamW, Linear, Optimizer, ParamsAdamW, VarBuilder, VarMap,
};

// ============================================================================
// DỰ ÁN 4.3: MIXTURE OF EXPERTS (MoE) — TOP-K ROUTER & LOAD BALANCING (CANDLE)
//
// Tại sao LLM hiện đại (Mixtral 8x7B, DeepSeek-V3) dùng MoE thay cho FFN đặc?
//   - Tăng tổng số tham số (dung lượng tri thức) lên gấp 4-8 lần, nhưng mỗi
//     token chỉ kích hoạt Top-K (thường K=2) chuyên gia -> chi phí tính toán
//     (FLOPs) lúc suy luận gần như không đổi!
//
// Cơ chế hoạt động của 1 lớp Sparse MoE:
//   1. Router tính xác suất: P = Softmax(W_gate * x)   [N_tokens, num_experts]
//   2. Chọn Top-K chuyên gia lớn nhất cho mỗi token, chuẩn hóa lại trọng số
//      Top-K sao cho tổng bằng 1.0.
//   3. Định tuyến thưa (Sparse Dispatch):
//      - Với mỗi chuyên gia e, chỉ gom đúng tập token chọn e -> chạy FFN_e
//      - Nhân đầu ra với trọng số gate tương ứng rồi cộng dồn (`index_add`)
//        về vị trí token gốc.
//   4. Load Balancing Loss (Switch Transformer / Mixtral):
//        L_aux = E * sum_{i=1..E} (f_i * P_i)
//      Trong đó:
//        - f_i: tỉ lệ token thực tế được giao cho chuyên gia i (từ Top-K mask)
//        - P_i: xác suất trung bình mà Router cấp cho chuyên gia i
//      Giá trị nhỏ nhất của L_aux là 1.0 (khi mọi chuyên gia nhận tải đều 1/E).
// ============================================================================

/// Một chuyên gia con (Expert FFN): Linear(d_model -> d_ff) -> SiLU -> Linear(d_ff -> d_model)
struct ExpertMlp {
    fc1: Linear,
    fc2: Linear,
}

impl ExpertMlp {
    fn new(d_model: usize, d_ff: usize, vb: VarBuilder) -> Result<Self> {
        Ok(Self {
            fc1: linear_no_bias(d_model, d_ff, vb.pp("fc1"))?,
            fc2: linear_no_bias(d_ff, d_model, vb.pp("fc2"))?,
        })
    }

    fn forward(&self, x: &Tensor) -> Result<Tensor> {
        self.fc2.forward(&silu(&self.fc1.forward(x)?)?)
    }
}

/// Lớp Mixture of Experts với Top-K Router và Load Balancing Loss
struct SparseMoeLayer {
    gate: Linear, // Mạng định tuyến: d_model -> num_experts
    experts: Vec<ExpertMlp>,
    num_experts: usize,
    top_k: usize,
}

impl SparseMoeLayer {
    fn new(
        d_model: usize,
        d_ff: usize,
        num_experts: usize,
        top_k: usize,
        vb: VarBuilder,
    ) -> Result<Self> {
        assert!(top_k >= 1 && top_k <= num_experts);
        let gate = linear_no_bias(d_model, num_experts, vb.pp("gate"))?;
        let mut experts = Vec::with_capacity(num_experts);
        for i in 0..num_experts {
            experts.push(ExpertMlp::new(d_model, d_ff, vb.pp(format!("expert_{i}")))?);
        }
        Ok(Self {
            gate,
            experts,
            num_experts,
            top_k,
        })
    }

    /// Forward: nhận x [B, L, d_model]
    /// Trả về:
    ///   - output: [B, L, d_model]
    ///   - aux_loss: scalar Tensor (Load Balancing Loss)
    ///   - expert_loads: tỉ lệ token thực tế mỗi chuyên gia xử lý (để theo dõi)
    fn forward(&self, x: &Tensor) -> Result<(Tensor, Tensor, Vec<f32>)> {
        let (b, l, d_model) = x.dims3()?;
        let n_tokens = b * l;
        let device = x.device();

        // Duỗi phẳng batch và seq_len thành danh sách token [N, d_model]
        let x_flat = x.reshape((n_tokens, d_model))?;

        // 1. Tính xác suất định tuyến P = Softmax(gate(x)): [N, E]
        let router_logits = self.gate.forward(&x_flat)?;
        let router_probs = softmax(&router_logits, D::Minus1)?;

        // 2. Chọn Top-K chuyên gia cho từng token (tạo mặt nạ nhị phân + danh sách token của từng expert)
        let probs_vec: Vec<f32> = router_probs.flatten_all()?.to_vec1()?;
        let mut mask_vec = vec![0.0f32; n_tokens * self.num_experts];
        let mut expert_tokens: Vec<Vec<u32>> = vec![Vec::new(); self.num_experts];

        for t in 0..n_tokens {
            let row = &probs_vec[t * self.num_experts..(t + 1) * self.num_experts];
            let mut pairs: Vec<(usize, f32)> = row.iter().copied().enumerate().collect();
            // Sắp xếp giảm dần theo xác suất để lấy Top-K
            pairs.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap());

            for &(expert_idx, _) in pairs.iter().take(self.top_k) {
                mask_vec[t * self.num_experts + expert_idx] = 1.0;
                expert_tokens[expert_idx].push(t as u32);
            }
        }

        // 3. Tạo tensor mặt nạ Top-K [N, E] và chuẩn hóa trọng số Top-K về tổng = 1.0
        //    Lưu ý: Phép nhân với `router_probs` giữ nguyên đồ thị Autograd để
        //    gradient chảy ngược về `self.gate`!
        let topk_mask = Tensor::from_vec(mask_vec, (n_tokens, self.num_experts), device)?;
        let masked_probs = (&router_probs * &topk_mask)?;
        let denom = (masked_probs.sum_keepdim(1)? + 1e-9)?;
        let norm_weights = masked_probs.broadcast_div(&denom)?; // [N, E]

        // 4. Tính Load Balancing Loss (Aux Loss):
        //    - f_i: trung bình số lần chuyên gia i được chọn (chia cho top_k để tổng f_i = 1)
        //    - P_i: xác suất trung bình Router cấp cho chuyên gia i
        //    - aux_loss = num_experts * sum(f_i * P_i)
        let f_i = (topk_mask.mean(0)? / (self.top_k as f64))?; // [E]
        let p_i = router_probs.mean(0)?; // [E]
        let aux_loss = ((&f_i * &p_i)?.sum_all()? * (self.num_experts as f64))?;
        let expert_loads: Vec<f32> = f_i.to_vec1()?;

        // 5. Định tuyến thưa (Sparse Dispatch):
        //    Mỗi chuyên gia CHỈ chạy forward trên đúng các token được giao cho nó.
        let mut out_flat = Tensor::zeros((n_tokens, d_model), DType::F32, device)?;

        for (e, token_ids) in expert_tokens.iter().enumerate() {
            if token_ids.is_empty() {
                continue;
            }
            let idx_tensor = Tensor::from_vec(token_ids.clone(), token_ids.len(), device)?;

            // Gom các token được giao cho chuyên gia `e`: [M, d_model]
            let x_e = x_flat.index_select(&idx_tensor, 0)?;
            // Chạy mạng FFN của chuyên gia `e`
            let y_e = self.experts[e].forward(&x_e)?;
            // Lấy trọng số gate tương ứng của chuyên gia `e`: [M, 1]
            let w_e = norm_weights.narrow(1, e, 1)?.index_select(&idx_tensor, 0)?;
            // Nhân trọng số và cộng dồn về đúng vị trí token trong `out_flat`
            let weighted_y_e = y_e.broadcast_mul(&w_e)?;
            out_flat = out_flat.index_add(&idx_tensor, &weighted_y_e, 0)?;
        }

        let output = out_flat.reshape((b, l, d_model))?;
        Ok((output, aux_loss, expert_loads))
    }
}

fn fmt_loads(loads: &[f32]) -> String {
    loads
        .iter()
        .enumerate()
        .map(|(i, v)| format!("E{}:{:4.1}%", i, v * 100.0))
        .collect::<Vec<_>>()
        .join(" | ")
}

fn main() -> Result<()> {
    let device = Device::Cpu;
    let (batch, seq_len, d_model, d_ff, num_experts, top_k) = (4, 16, 32, 64, 4, 2);
    let aux_weight = 0.1; // Hệ số phạt mất cân bằng tải

    let varmap = VarMap::new();
    let vb = VarBuilder::from_varmap(&varmap, DType::F32, &device);
    let moe = SparseMoeLayer::new(d_model, d_ff, num_experts, top_k, vb.pp("moe"))?;

    // Tạo dữ liệu giả lập gồm 64 token (4 x 16)
    let x = Tensor::randn(0f32, 1.0, (batch, seq_len, d_model), &device)?;
    let target = (x.sin()? * 0.5 + x.cos()? * 0.3)?;

    let mut opt = AdamW::new(
        varmap.all_vars(),
        ParamsAdamW {
            lr: 0.02,
            ..Default::default()
        },
    )?;

    println!(
        "=== TRAIN SPARSE MoE ({num_experts} Experts, Top-{top_k}, aux_weight={aux_weight}) ==="
    );
    for step in 1..=80 {
        let (pred, aux_loss, loads) = moe.forward(&x)?;
        let task_loss = (pred - &target)?.sqr()?.mean_all()?;

        // Tổng hàm mất mát = Task Loss + alpha * Load Balancing Loss
        let total_loss = (&task_loss + (&aux_loss * aux_weight)?)?;
        opt.backward_step(&total_loss)?;

        if step == 1 || step % 20 == 0 {
            println!(
                "  Step {:2}: task_loss={:.5} | aux_loss={:.4} (ideal=1.0) | Loads: [{}]",
                step,
                task_loss.to_scalar::<f32>()?,
                aux_loss.to_scalar::<f32>()?,
                fmt_loads(&loads)
            );
        }
    }

    Ok(())
}

// Bước 3: Chạy kiểm chứng
// Bash

// cargo run --release
// Bạn sẽ thấy task_loss giảm mạnh, aux_loss bám sát mức lý tưởng 1.00xx, và tải giữa 4 chuyên gia E0..E3 được phân bổ đều quanh mức ~25%.

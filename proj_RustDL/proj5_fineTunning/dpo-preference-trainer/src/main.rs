use std::collections::HashMap;

use candle_core::{DType, Device, Module, Result, Tensor, D};
use candle_nn::{
    embedding, linear,
    ops::{log_softmax, sigmoid},
    AdamW, Embedding, Linear, Optimizer, ParamsAdamW, VarBuilder, VarMap,
};

// ============================================================================
// DỰ ÁN 5.2: DIRECT PREFERENCE OPTIMIZATION (DPO) TRAINER (CANDLE)
//
// Tại sao DPO thay thế RLHF/PPO trong hầu hết các pipeline căn chỉnh LLM?
//   - RLHF truyền thống cần 4 mô hình cùng lúc (Policy, Reference, Reward, Critic)
//     -> cực tốn VRAM và khó ổn định.
//   - DPO chứng minh toán học rằng có thể loại bỏ hoàn toàn mạng Reward riêng,
//     tối ưu trực tiếp Policy trên tập cặp dữ liệu (prompt, y_chosen, y_rejected):
//
//   Công thức DPO Loss:
//     pi_logratios  = log pi(y_w | x) - log pi(y_l | x)
//     ref_logratios = log ref(y_w | x) - log ref(y_l | x)
//     logits        = beta * (pi_logratios - ref_logratios)
//     L_DPO         = -mean( log( sigmoid(logits) ) )
//
//   Trong đó:
//     - y_w (chosen): câu trả lời tốt (được con người ưa thích).
//     - y_l (rejected): câu trả lời kém.
//     - beta: hệ số phạt độ lệch KL so với mô hình gốc `ref` (thường 0.1 - 0.5).
//     - Implicit Reward (phần thưởng ngầm): r(x, y) = beta * (log pi - log ref).
// ============================================================================

/// Mô hình ngôn ngữ mini (Tiny Policy LM): Embedding -> Linear -> ReLU -> LM Head
struct TinyPolicyLm {
    emb: Embedding,
    fc1: Linear,
    lm_head: Linear,
}

impl TinyPolicyLm {
    fn new(vocab_size: usize, d_model: usize, vb: VarBuilder) -> Result<Self> {
        Ok(Self {
            emb: embedding(vocab_size, d_model, vb.pp("emb"))?,
            fc1: linear(d_model, d_model, vb.pp("fc1"))?,
            lm_head: linear(d_model, vocab_size, vb.pp("lm_head"))?,
        })
    }

    /// Forward: nhận token IDs [B, T] -> trả về logits [B, T, V]
    fn forward(&self, input_ids: &Tensor) -> Result<Tensor> {
        let h = self.emb.forward(input_ids)?;
        let h = self.fc1.forward(&h)?.relu()?;
        self.lm_head.forward(&h)
    }

    /// Tính tổng log-probability của chuỗi mục tiêu (Next-Token Prediction):
    ///   Input:  seq[:, 0..T-1]
    ///   Target: seq[:, 1..T]
    ///   Trả về vector [B] là tổng log P(y_t | y_<t) của từng mẫu trong batch.
    fn sequence_log_probs(&self, seq: &Tensor) -> Result<Tensor> {
        let (_b, t) = seq.dims2()?;
        let inputs = seq.narrow(1, 0, t - 1)?; // [B, T-1]
        let targets = seq.narrow(1, 1, t - 1)?; // [B, T-1]

        let logits = self.forward(&inputs)?; // [B, T-1, V]
        let log_probs = log_softmax(&logits, D::Minus1)?;

        // Lấy đúng log_prob tại chỉ số token thật `targets`
        let token_log_probs = log_probs.gather(&targets.unsqueeze(2)?, 2)?.squeeze(2)?; // [B, T-1]

        // Cộng dồn dọc theo chiều thời gian để ra log P(toàn bộ chuỗi)
        token_log_probs.sum(1) // [B]
    }
}

/// Hàm mất mát DPO: trả về (loss, chosen_reward_mean, rejected_reward_mean)
fn dpo_loss(
    policy_chosen_logp: &Tensor,
    policy_rejected_logp: &Tensor,
    ref_chosen_logp: &Tensor,
    ref_rejected_logp: &Tensor,
    beta: f64,
) -> Result<(Tensor, f32, f32)> {
    // 1. Tính chênh lệch log-ratio giữa Chosen và Rejected
    let pi_logratios = (policy_chosen_logp - policy_rejected_logp)?;
    let ref_logratios = (ref_chosen_logp - ref_rejected_logp)?;

    // 2. DPO logits = beta * (pi_logratios - ref_logratios)
    let logits = ((pi_logratios - ref_logratios)? * beta)?;

    // 3. L_DPO = -mean(log(sigmoid(logits)))
    let probs = (sigmoid(&logits)? + 1e-7)?;
    let loss = probs.log()?.neg()?.mean_all()?;

    // 4. Tính Implicit Reward để theo dõi quá trình căn chỉnh:
    //    r_chosen   = beta * (log pi(y_w) - log ref(y_w))
    //    r_rejected = beta * (log pi(y_l) - log ref(y_l))
    let r_chosen = ((policy_chosen_logp - ref_chosen_logp)? * beta)?
        .mean_all()?
        .to_scalar::<f32>()?;
    let r_rejected = ((policy_rejected_logp - ref_rejected_logp)? * beta)?
        .mean_all()?
        .to_scalar::<f32>()?;

    Ok((loss, r_chosen, r_rejected))
}

fn main() -> Result<()> {
    let device = Device::Cpu;
    let (vocab_size, d_model, beta) = (20, 32, 0.2);

    // 1. Khởi tạo mô hình Policy (có thể học)
    let policy_varmap = VarMap::new();
    let policy_vb = VarBuilder::from_varmap(&policy_varmap, DType::F32, &device);
    let policy = TinyPolicyLm::new(vocab_size, d_model, policy_vb)?;

    // 2. Sao chép chính xác trọng số ban đầu sang Reference Model (ĐÓNG BĂNG hoàn toàn)
    //    Nhờ detach thành Tensor thường, ref_model không nằm trong đồ thị Autograd của AdamW.
    let ref_tensors: HashMap<String, Tensor> = policy_varmap
        .data()
        .lock()
        .unwrap()
        .iter()
        .map(|(name, var)| (name.clone(), var.as_tensor().detach()))
        .collect();
    let ref_vb = VarBuilder::from_tensors(ref_tensors, DType::F32, &device);
    let ref_model = TinyPolicyLm::new(vocab_size, d_model, ref_vb)?;

    // 3. Tập dữ liệu cặp sở thích (Preference Dataset): [Prompt + Response]
    //    Ví dụ 3 mẫu có chung phần đầu (prompt) nhưng phần trả lời khác nhau:
    //      - chosen:   các chuỗi có cấu trúc tốt (ưu tiên tăng xác suất)
    //      - rejected: các chuỗi kém chất lượng (ưu tiên giảm xác suất)
    let chosen_seqs = Tensor::new(
        &[
            [1u32, 2, 5, 6, 7, 8],
            [1u32, 3, 9, 10, 11, 12],
            [2u32, 4, 6, 8, 10, 14],
        ],
        &device,
    )?;
    let rejected_seqs = Tensor::new(
        &[
            [1u32, 2, 15, 16, 17, 18],
            [1u32, 3, 18, 17, 16, 15],
            [2u32, 4, 19, 19, 18, 17],
        ],
        &device,
    )?;

    // Tính sẵn log_prob của Reference Model (vì ref_model đóng băng nên chỉ cần tính 1 lần!)
    let ref_chosen_logp = ref_model.sequence_log_probs(&chosen_seqs)?;
    let ref_rejected_logp = ref_model.sequence_log_probs(&rejected_seqs)?;

    let mut opt = AdamW::new(
        policy_varmap.all_vars(),
        ParamsAdamW {
            lr: 0.02,
            ..Default::default()
        },
    )?;

    println!("=== TRAIN DPO PREFERENCE ALIGNMENT (beta = {beta}) ===");
    println!("(Tai Step 0, policy == ref -> DPO loss ly thuyet = ln(2) = 0.6931)\n");

    for step in 0..=40 {
        let pi_chosen_logp = policy.sequence_log_probs(&chosen_seqs)?;
        let pi_rejected_logp = policy.sequence_log_probs(&rejected_seqs)?;

        let (loss, r_chosen, r_rejected) = dpo_loss(
            &pi_chosen_logp,
            &pi_rejected_logp,
            &ref_chosen_logp,
            &ref_rejected_logp,
            beta,
        )?;

        if step == 0 || step % 10 == 0 {
            let margin = r_chosen - r_rejected;
            println!(
                "  Step {:2}: dpo_loss = {:.5} | r_chosen = {:+.4} | r_rejected = {:+.4} | margin = {:+.4}",
                step,
                loss.to_scalar::<f32>()?,
                r_chosen,
                r_rejected,
                margin
            );
        }

        if step < 40 {
            opt.backward_step(&loss)?;
        }
    }

    Ok(())
}

// Bước 3: Chạy kiểm chứngBashcargo run --release
// Bạn sẽ thấy ngay tại Step 0, dpo_loss = 0.69315 (khớp chuẩn $\ln 2$) và margin = +0.0000; đến Step 40, dpo_loss tụt sát 0.00x, r_chosen tăng dương mạnh còn r_rejected tụt âm sâu.

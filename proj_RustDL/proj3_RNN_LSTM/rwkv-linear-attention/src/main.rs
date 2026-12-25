use candle_core::{DType, Device, Module, Result, Tensor};
use candle_nn::{
    layer_norm, linear_no_bias, ops::sigmoid, AdamW, Init, LayerNorm, Linear, Optimizer,
    ParamsAdamW, VarBuilder, VarMap,
};

// ============================================================================
// DỰ ÁN 3.3: RWKV LINEAR ATTENTION (TIME-MIXING & CHANNEL-MIXING - CANDLE)
//
// Điểm đặc biệt của RWKV (Peng et al., 2023):
//   - Kết hợp ưu điểm của Transformer (xử lý chuỗi song song lúc train) và
//     RNN (suy luận từng token chỉ tốn O(1) bộ nhớ, không cần KV-Cache phình to).
//
// 1. Token Shift (Time-Shift):
//      x'_t = mu * x_t + (1 - mu) * x_{t-1}
//    Trộn nhẹ token hiện tại với token ngay trước đó trước khi chiếu qua Linear.
//
// 2. Time-Mixing (WKV - Weighted Key Value):
//      r_t = sigmoid(W_r * x'_r)     (Receptance: cổng lọc thông tin đầu ra)
//      k_t = W_k * x'_k              (Key)
//      v_t = W_v * x'_v              (Value)
//      w   = -exp(time_decay) < 0    (Hệ số suy giảm ký ức theo thời gian)
//      u   = time_first              (Trọng số ưu tiên riêng cho token hiện tại)
//
//    Để tránh tràn số exp() khi chuỗi dài, RWKV lưu trạng thái cố định O(1) gồm
//    3 vector (aa, bb, pp) cỡ [B, C] theo kỹ thuật log-sum-exp (giữ max `pp`):
//      p     = max(pp, u + k_t)
//      wkv_t = (exp(pp - p) * aa + exp(u + k_t - p) * v_t)
//            / (exp(pp - p) * bb + exp(u + k_t - p))
//      out_t = W_o * (r_t * wkv_t)
//
// 3. Channel-Mixing (thay cho FFN của Transformer):
//      r_t   = sigmoid(W_r * x'_r)
//      k_t   = ReLU(W_k * x'_k)^2    (Squared ReLU: kích hoạt thưa và sắc nét)
//      out_t = r_t * (W_v * k_t)
// ============================================================================

/// Trạng thái cố định O(1) của 1 RWKV Block khi suy luận kiểu RNN
struct RwkvState {
    // Trạng thái của Time-Mixing
    last_x_time: Tensor, // x_{t-1} để làm Token Shift: [B, C]
    aa: Tensor,          // Tử số tích lũy WKV: [B, C]
    bb: Tensor,          // Mẫu số tích lũy WKV: [B, C]
    pp: Tensor,          // Giá trị max exponent để chống overflow: [B, C]
    // Trạng thái của Channel-Mixing
    last_x_chan: Tensor, // x_{t-1} của nhánh Channel-Mixing: [B, C]
}

impl RwkvState {
    fn zeros(batch: usize, d_model: usize, device: &Device) -> Result<Self> {
        let z = Tensor::zeros((batch, d_model), DType::F32, device)?;
        // Khởi tạo pp = -1e30 (xấp xỉ -inf nhưng tránh NaN khi trừ)
        let neg_big = Tensor::new(-1e30f32, device)?.broadcast_as((batch, d_model))?;
        Ok(Self {
            last_x_time: z.clone(),
            aa: z.clone(),
            bb: z.clone(),
            pp: neg_big,
            last_x_chan: z,
        })
    }
}

/// Khối Time-Mixing: Trộn thông tin dọc theo chiều thời gian (tương đương Attention)
struct TimeMixing {
    time_decay: Tensor, // [C]
    time_first: Tensor, // [C]
    mix_k: Tensor,      // Hệ số mu_k cho Token Shift: [1, C]
    mix_v: Tensor,      // Hệ số mu_v
    mix_r: Tensor,      // Hệ số mu_r
    key: Linear,
    value: Linear,
    receptance: Linear,
    output: Linear,
}

impl TimeMixing {
    fn new(d_model: usize, vb: VarBuilder) -> Result<Self> {
        Ok(Self {
            time_decay: vb.get_with_hints(
                d_model,
                "time_decay",
                Init::Uniform { lo: -1.0, up: 0.0 },
            )?,
            time_first: vb.get_with_hints(d_model, "time_first", Init::Const(0.0))?,
            mix_k: vb.get_with_hints((1, d_model), "mix_k", Init::Const(0.5))?,
            mix_v: vb.get_with_hints((1, d_model), "mix_v", Init::Const(0.5))?,
            mix_r: vb.get_with_hints((1, d_model), "mix_r", Init::Const(0.5))?,
            key: linear_no_bias(d_model, d_model, vb.pp("key"))?,
            value: linear_no_bias(d_model, d_model, vb.pp("value"))?,
            receptance: linear_no_bias(d_model, d_model, vb.pp("receptance"))?,
            output: linear_no_bias(d_model, d_model, vb.pp("output"))?,
        })
    }

    /// Trộn x_t và x_{t-1}: mu * x_t + (1 - mu) * x_{t-1}
    fn lerp(x: &Tensor, prev: &Tensor, mu: &Tensor) -> Result<Tensor> {
        let one_minus = (Tensor::ones_like(mu)? - mu)?;
        x.broadcast_mul(mu)? + prev.broadcast_mul(&one_minus)?
    }

    /// Cập nhật 1 bước WKV ổn định số học với state (aa, bb, pp) kích thước cố định O(1)
    fn wkv_step(
        &self,
        k: &Tensor,
        v: &Tensor,
        aa: &Tensor,
        bb: &Tensor,
        pp: &Tensor,
    ) -> Result<(Tensor, Tensor, Tensor, Tensor)> {
        let w = self.time_decay.exp()?.neg()?.unsqueeze(0)?; // [1, C], luôn < 0
        let u = self.time_first.unsqueeze(0)?; // [1, C]

        // 1. Tính đầu ra wkv_t tại bước hiện tại (kết hợp quá khứ `pp` và hiện tại `u + k`)
        let uk = k.broadcast_add(&u)?;
        let p = pp.maximum(&uk)?;
        let e1 = (pp - &p)?.exp()?;
        let e2 = (uk - &p)?.exp()?;
        let wkv = ((&e1 * aa)? + (&e2 * v)?)? / ((&e1 * bb)? + &e2)?;

        // 2. Cập nhật state (aa, bb, pp) cho bước kế tiếp (suy giảm quá khứ theo `w`)
        let pw = pp.broadcast_add(&w)?;
        let p_next = pw.maximum(k)?;
        let e1_n = (pw - &p_next)?.exp()?;
        let e2_n = (k - &p_next)?.exp()?;
        let aa_next = ((&e1_n * aa)? + (&e2_n * v)?)?;
        let bb_next = ((&e1_n * bb)? + &e2_n)?;

        Ok((wkv, aa_next, bb_next, p_next))
    }

    /// Chế độ suy luận RNN (1 token/lần, bộ nhớ O(1))
    fn forward_step(&self, x: &Tensor, state: &mut RwkvState) -> Result<Tensor> {
        let xk = Self::lerp(x, &state.last_x_time, &self.mix_k)?;
        let xv = Self::lerp(x, &state.last_x_time, &self.mix_v)?;
        let xr = Self::lerp(x, &state.last_x_time, &self.mix_r)?;
        state.last_x_time = x.clone();

        let r = sigmoid(&self.receptance.forward(&xr)?)?;
        let k = self.key.forward(&xk)?;
        let v = self.value.forward(&xv)?;

        let (wkv, aa, bb, pp) = self.wkv_step(&k, &v, &state.aa, &state.bb, &state.pp)?;
        state.aa = aa;
        state.bb = bb;
        state.pp = pp;

        self.output.forward(&(r * wkv)?)
    }

    /// Chế độ huấn luyện chuỗi (chiếu K, V, R song song cho cả chuỗi [B, T, C] cùng lúc)
    fn forward_seq(&self, x: &Tensor) -> Result<Tensor> {
        let (b, t, c) = x.dims3()?;
        let device = x.device();

        // Tạo chuỗi dịch phải 1 bước: [0, x_0, x_1, ..., x_{T-2}]
        let zero_first = Tensor::zeros((b, 1, c), DType::F32, device)?;
        let x_prev = if t > 1 {
            Tensor::cat(&[&zero_first, &x.narrow(1, 0, t - 1)?], 1)?
        } else {
            zero_first
        };

        let mk = self.mix_k.unsqueeze(0)?; // [1, 1, C]
        let mv = self.mix_v.unsqueeze(0)?;
        let mr = self.mix_r.unsqueeze(0)?;

        // Tính song song toàn bộ R, K, V cho cả chuỗi trong 3 phép nhân ma trận lớn
        let r_all = sigmoid(&self.receptance.forward(&Self::lerp(x, &x_prev, &mr)?)?)?;
        let k_all = self.key.forward(&Self::lerp(x, &x_prev, &mk)?)?;
        let v_all = self.value.forward(&Self::lerp(x, &x_prev, &mv)?)?;

        let mut aa = Tensor::zeros((b, c), DType::F32, device)?;
        let mut bb = Tensor::zeros((b, c), DType::F32, device)?;
        let mut pp = Tensor::new(-1e30f32, device)?.broadcast_as((b, c))?;
        let mut wkvs = Vec::with_capacity(t);

        for step in 0..t {
            let k_t = k_all.narrow(1, step, 1)?.squeeze(1)?;
            let v_t = v_all.narrow(1, step, 1)?.squeeze(1)?;
            let (wkv_t, aa_n, bb_n, pp_n) = self.wkv_step(&k_t, &v_t, &aa, &bb, &pp)?;
            aa = aa_n;
            bb = bb_n;
            pp = pp_n;
            wkvs.push(wkv_t.unsqueeze(1)?);
        }

        let wkv_all = Tensor::cat(&wkvs, 1)?; // [B, T, C]
        self.output.forward(&(r_all * wkv_all)?)
    }
}

/// Khối Channel-Mixing: Trộn thông tin giữa các kênh (tương đương FFN dùng Squared ReLU)
struct ChannelMixing {
    mix_k: Tensor,
    mix_r: Tensor,
    key: Linear,
    value: Linear,
    receptance: Linear,
}

impl ChannelMixing {
    fn new(d_model: usize, hidden_dim: usize, vb: VarBuilder) -> Result<Self> {
        Ok(Self {
            mix_k: vb.get_with_hints((1, d_model), "mix_k", Init::Const(0.5))?,
            mix_r: vb.get_with_hints((1, d_model), "mix_r", Init::Const(0.5))?,
            key: linear_no_bias(d_model, hidden_dim, vb.pp("key"))?,
            value: linear_no_bias(hidden_dim, d_model, vb.pp("value"))?,
            receptance: linear_no_bias(d_model, d_model, vb.pp("receptance"))?,
        })
    }

    fn forward_step(&self, x: &Tensor, state: &mut RwkvState) -> Result<Tensor> {
        let xk = TimeMixing::lerp(x, &state.last_x_chan, &self.mix_k)?;
        let xr = TimeMixing::lerp(x, &state.last_x_chan, &self.mix_r)?;
        state.last_x_chan = x.clone();

        let r = sigmoid(&self.receptance.forward(&xr)?)?;
        let k = self.key.forward(&xk)?.relu()?.sqr()?; // Squared ReLU: max(0, x)^2
        r * self.value.forward(&k)?
    }

    fn forward_seq(&self, x: &Tensor) -> Result<Tensor> {
        let (b, t, c) = x.dims3()?;
        let zero_first = Tensor::zeros((b, 1, c), DType::F32, x.device())?;
        let x_prev = if t > 1 {
            Tensor::cat(&[&zero_first, &x.narrow(1, 0, t - 1)?], 1)?
        } else {
            zero_first
        };

        let xk = TimeMixing::lerp(x, &x_prev, &self.mix_k.unsqueeze(0)?)?;
        let xr = TimeMixing::lerp(x, &x_prev, &self.mix_r.unsqueeze(0)?)?;

        let r = sigmoid(&self.receptance.forward(&xr)?)?;
        let k = self.key.forward(&xk)?.relu()?.sqr()?;
        r * self.value.forward(&k)?
    }
}

/// Một RWKV Block hoàn chỉnh: Pre-LayerNorm + Time-Mixing + Pre-LayerNorm + Channel-Mixing
struct RwkvBlock {
    ln1: LayerNorm,
    ln2: LayerNorm,
    time_mix: TimeMixing,
    chan_mix: ChannelMixing,
}

impl RwkvBlock {
    fn new(d_model: usize, vb: VarBuilder) -> Result<Self> {
        Ok(Self {
            ln1: layer_norm(d_model, 1e-5, vb.pp("ln1"))?,
            ln2: layer_norm(d_model, 1e-5, vb.pp("ln2"))?,
            time_mix: TimeMixing::new(d_model, vb.pp("time_mix"))?,
            chan_mix: ChannelMixing::new(d_model, d_model * 3, vb.pp("chan_mix"))?,
        })
    }

    fn forward_seq(&self, x: &Tensor) -> Result<Tensor> {
        let x = (x + self.time_mix.forward_seq(&self.ln1.forward(x)?)?)?;
        &x + self.chan_mix.forward_seq(&self.ln2.forward(&x)?)?
    }

    fn forward_step(&self, x_t: &Tensor, state: &mut RwkvState) -> Result<Tensor> {
        let x = (x_t + self.time_mix.forward_step(&self.ln1.forward(x_t)?, state)?)?;
        &x + self.chan_mix.forward_step(&self.ln2.forward(&x)?, state)?
    }
}

fn main() -> Result<()> {
    let device = Device::Cpu;
    let (batch, seq_len, d_model) = (2, 16, 16);

    let varmap = VarMap::new();
    let vb = VarBuilder::from_varmap(&varmap, DType::F32, &device);
    let block = RwkvBlock::new(d_model, vb.pp("rwkv"))?;

    // ========================================================================
    // THÍ NGHIỆM 1: Kiểm chứng Sequence Mode == RNN Step-by-Step O(1) Mode
    // ========================================================================
    println!("=== 1. KIEM CHUNG SEQUENCE MODE vs RNN O(1) INFERENCE MODE ===");
    let x = Tensor::randn(0f32, 1.0, (batch, seq_len, d_model), &device)?;

    // Cách A: Chạy toàn bộ chuỗi (Training mode)
    let out_seq = block.forward_seq(&x)?;

    // Cách B: Chạy từng token 1 với state cố định O(1) (Inference mode)
    let mut state = RwkvState::zeros(batch, d_model, &device)?;
    let mut step_outs = Vec::with_capacity(seq_len);
    for t in 0..seq_len {
        let x_t = x.narrow(1, t, 1)?.squeeze(1)?;
        let y_t = block.forward_step(&x_t, &mut state)?;
        step_outs.push(y_t.unsqueeze(1)?);
    }
    let out_rnn = Tensor::cat(&step_outs, 1)?;

    let max_diff = (out_seq - out_rnn)?.abs()?.max_all()?.to_scalar::<f32>()?;
    println!("  Max diff (Sequence vs RNN O(1)) = {:.8}", max_diff);
    assert!(max_diff < 1e-5, "Sequence and RNN modes diverged!");
    println!("  -> PASS: Hai che do khop nhau tuyet doi!\n");

    // ========================================================================
    // THÍ NGHIỆM 2: Train RWKV Block học bài toán nhớ tín hiệu trễ (x[t] + 0.5*x[t-1])
    // ========================================================================
    println!("=== 2. TRAIN RWKV BLOCK (ADAMW) ===");
    let zero_first = Tensor::zeros((batch, 1, d_model), DType::F32, &device)?;
    let x_prev = Tensor::cat(&[&zero_first, &x.narrow(1, 0, seq_len - 1)?], 1)?;
    let target = (&x + (&x_prev * 0.5)?)?;

    let mut opt = AdamW::new(
        varmap.all_vars(),
        ParamsAdamW {
            lr: 0.03,
            ..Default::default()
        },
    )?;

    for step in 1..=60 {
        let pred = block.forward_seq(&x)?;
        let loss = (pred - &target)?.sqr()?.mean_all()?;
        opt.backward_step(&loss)?;

        if step == 1 || step % 15 == 0 {
            println!(
                "  Step {:2}: MSE loss = {:.6}",
                step,
                loss.to_scalar::<f32>()?
            );
        }
    }

    Ok(())
}

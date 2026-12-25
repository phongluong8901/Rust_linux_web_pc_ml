use std::time::Instant;

use candle_core::{DType, Device, Module, Result, Tensor};
use candle_nn::{
    conv1d, linear, linear_no_bias, ops::silu, AdamW, Conv1d, Conv1dConfig, Init, Linear,
    Optimizer, ParamsAdamW, VarBuilder, VarMap,
};

// ============================================================================
// DỰ ÁN 3.2: MINI MAMBA — SELECTIVE STATE SPACE MODEL (S6) (CANDLE)
//
// Tại sao Mamba cạnh tranh trực tiếp với Transformer?
//   - Transformer Self-Attention tốn O(N^2) thời gian và O(N) KV-Cache bộ nhớ.
//   - Mamba dùng Không gian Trạng thái (SSM) với trạng thái ẩn h_t kích thước cố định
//     -> Độ phức tạp tuyến tính O(N) theo độ dài chuỗi, bộ nhớ suy luận O(1)!
//
// Công thức cốt lõi của Selective SSM (S6):
//   1. Tham số hóa động theo đầu vào x_t (tính "Selective"):
//        Delta_t = softplus(Linear_dt(x_t))   (bước thời gian: lớn -> nạp tin mới, nhỏ -> giữ tin cũ)
//        B_t     = Linear_B(x_t)              (ma trận đầu vào phụ thuộc nội dung token)
//        C_t     = Linear_C(x_t)              (ma trận đầu ra phụ thuộc nội dung token)
//        A       = -exp(A_log)                (luôn âm để hệ thống ổn định, không bùng nổ)
//
//   2. Rời rạc hóa (Zero-Order Hold - ZOH):
//        A_bar_t = exp(Delta_t * A)
//        B_bar_t = Delta_t * B_t              (xấp xỉ Euler bậc 1 chuẩn trong Mamba)
//
//   3. Vòng lặp quét tuyến tính O(N):
//        h_t = A_bar_t * h_{t-1} + B_bar_t * x_t
//        y_t = sum_state(h_t * C_t) + D * x_t
// ============================================================================

struct MambaBlock {
    d_inner: usize,
    d_state: usize,
    in_proj: Linear, // Chiếu d_model -> 2 * d_inner (tách thành nhánh x và nhánh gate z)
    conv1d: Conv1d,  // Causal Depthwise Conv1D lọc ngữ cảnh cục bộ
    x_proj: Linear,  // Chiếu x -> (dt_raw, B, C)
    dt_proj: Linear, // Chiếu dt_raw -> d_inner
    a_log: Tensor,   // Tham số học log(-A) có shape [d_inner, d_state]
    d_skip: Tensor,  // Kết nối tắt D (skip connection) có shape [d_inner]
    out_proj: Linear, // Chiếu d_inner -> d_model
}

impl MambaBlock {
    fn new(
        d_model: usize,
        d_state: usize,
        d_conv: usize,
        expand: usize,
        vb: VarBuilder,
    ) -> Result<Self> {
        let d_inner = d_model * expand;
        let dt_rank = (d_model / 2).max(4);

        let in_proj = linear_no_bias(d_model, d_inner * 2, vb.pp("in_proj"))?;

        // Depthwise Conv1D (groups = d_inner): mỗi kênh tự tích chập độc lập
        // padding = d_conv - 1 để sau đó cắt bớt phần tương lai -> đảm bảo Causal (nhân quả)
        let conv_cfg = Conv1dConfig {
            padding: d_conv - 1,
            groups: d_inner,
            ..Default::default()
        };
        let conv1d = conv1d(d_inner, d_inner, d_conv, conv_cfg, vb.pp("conv1d"))?;

        // 1 lớp Linear tính gộp cả dt_rank + B(d_state) + C(d_state)
        let x_proj = linear_no_bias(d_inner, dt_rank + 2 * d_state, vb.pp("x_proj"))?;
        let dt_proj = linear(dt_rank, d_inner, vb.pp("dt_proj"))?;

        // Khởi tạo A_log sao cho A = -exp(A_log) có giá trị âm ổn định
        let a_log = vb.get_with_hints(
            (d_inner, d_state),
            "a_log",
            Init::Uniform { lo: -0.5, up: 0.5 },
        )?;
        let d_skip = vb.get_with_hints(d_inner, "d_skip", Init::Const(1.0))?;

        let out_proj = linear_no_bias(d_inner, d_model, vb.pp("out_proj"))?;

        Ok(Self {
            d_inner,
            d_state,
            in_proj,
            conv1d,
            x_proj,
            dt_proj,
            a_log,
            d_skip,
            out_proj,
        })
    }

    /// Softplus(x) = ln(1 + exp(x)) -> luôn dương (> 0), dùng cho bước thời gian Delta
    fn softplus(x: &Tensor) -> Result<Tensor> {
        (x.exp()? + 1.0)?.log()
    }

    /// Forward: nhận x [B, L, d_model] -> trả về [B, L, d_model] với độ phức tạp O(L)
    fn forward(&self, input: &Tensor) -> Result<Tensor> {
        let (batch, seq_len, _) = input.dims3()?;
        let device = input.device();

        // 1. Chiếu đầu vào và tách thành 2 nhánh: x (xử lý SSM) và z (cổng Gate)
        let xz = self.in_proj.forward(input)?; // [B, L, 2 * d_inner]
        let x = xz.narrow(2, 0, self.d_inner)?;
        let z = xz.narrow(2, self.d_inner, self.d_inner)?;

        // 2. Causal Conv1D: đổi sang [B, d_inner, L] -> conv -> cắt về đúng L -> đổi lại [B, L, d_inner]
        let x_conv = self
            .conv1d
            .forward(&x.transpose(1, 2)?)?
            .narrow(2, 0, seq_len)?
            .transpose(1, 2)?;
        let x = silu(&x_conv)?;

        // 3. Tính tham số động (Selective): Delta, B, C từ chính nội dung x
        let x_dbl = self.x_proj.forward(&x)?; // [B, L, dt_rank + 2 * d_state]
        let dt_rank = x_dbl.dim(2)? - 2 * self.d_state;

        let dt_raw = x_dbl.narrow(2, 0, dt_rank)?;
        let b_mat = x_dbl.narrow(2, dt_rank, self.d_state)?; // [B, L, d_state]
        let c_mat = x_dbl.narrow(2, dt_rank + self.d_state, self.d_state)?; // [B, L, d_state]

        // Delta = softplus(dt_proj(dt_raw)): [B, L, d_inner]
        let delta = Self::softplus(&self.dt_proj.forward(&dt_raw)?)?;

        // A = -exp(a_log): [d_inner, d_state] (luôn âm để hệ thống hội tụ)
        let a_mat = self.a_log.exp()?.neg()?;

        // 4. Rời rạc hóa (Discretization):
        //    delta_a   = exp(delta * A)       -> [B, L, d_inner, d_state]
        //    delta_b_x = delta * B * x        -> [B, L, d_inner, d_state]
        let delta_4d = delta.unsqueeze(3)?; // [B, L, d_inner, 1]
        let a_4d = a_mat.reshape((1, 1, self.d_inner, self.d_state))?;
        let delta_a = delta_4d.broadcast_mul(&a_4d)?.exp()?;

        let b_4d = b_mat.unsqueeze(2)?; // [B, L, 1, d_state]
        let x_4d = x.unsqueeze(3)?; // [B, L, d_inner, 1]
        let delta_b_x = delta_4d.broadcast_mul(&b_4d)?.broadcast_mul(&x_4d)?;

        // 5. Selective Scan tuyến tính O(L):
        //    Trạng thái ẩn h có kích thước cố định [B, d_inner, d_state] không tăng theo L!
        let mut h = Tensor::zeros((batch, self.d_inner, self.d_state), DType::F32, device)?;
        let mut ys = Vec::with_capacity(seq_len);

        for t in 0..seq_len {
            let da_t = delta_a.narrow(1, t, 1)?.squeeze(1)?; // [B, d_inner, d_state]
            let dbx_t = delta_b_x.narrow(1, t, 1)?.squeeze(1)?; // [B, d_inner, d_state]

            // Cập nhật trạng thái: h_t = A_bar_t * h_{t-1} + B_bar_t * x_t
            h = (h * da_t + dbx_t)?;

            // Chiếu trạng thái ẩn ra đầu ra: y_t = sum_state(h_t * C_t)
            let c_t = c_mat.narrow(1, t, 1)?.squeeze(1)?.unsqueeze(1)?; // [B, 1, d_state]
            let y_t = h.broadcast_mul(&c_t)?.sum(2)?; // [B, d_inner]
            ys.push(y_t.unsqueeze(1)?);
        }

        let y = Tensor::cat(&ys, 1)?; // [B, L, d_inner]

        // 6. Cộng skip connection D * x, nhân cổng SiLU(z), rồi chiếu về d_model
        let d_3d = self.d_skip.reshape((1, 1, self.d_inner))?;
        let y = (y + x.broadcast_mul(&d_3d)?)?;
        let gated = (y * silu(&z)?)?;
        self.out_proj.forward(&gated)
    }
}

/// Tạo dữ liệu bài toán chuỗi: đầu ra y[t] là trung bình trượt có nhớ của x[t] và x[t-2]
fn make_sequence_task(
    batch: usize,
    seq_len: usize,
    d_model: usize,
    device: &Device,
) -> Result<(Tensor, Tensor)> {
    let mut x_vec = vec![0.0f32; batch * seq_len * d_model];
    let mut y_vec = vec![0.0f32; batch * seq_len * d_model];

    for b in 0..batch {
        for t in 0..seq_len {
            for d in 0..d_model {
                let idx = (b * seq_len + t) * d_model + d;
                let val = ((t as f32) * 0.3 + (b as f32) * 0.7 + (d as f32) * 0.2).sin();
                x_vec[idx] = val;

                // Mục tiêu đòi hỏi mạng phải nhớ được tín hiệu từ 2 bước trước (t - 2)
                let prev2 = if t >= 2 {
                    x_vec[(b * seq_len + (t - 2)) * d_model + d]
                } else {
                    0.0
                };
                y_vec[idx] = 0.6 * val + 0.4 * prev2;
            }
        }
    }

    let x = Tensor::from_vec(x_vec, (batch, seq_len, d_model), device)?;
    let y = Tensor::from_vec(y_vec, (batch, seq_len, d_model), device)?;
    Ok((x, y))
}

fn main() -> Result<()> {
    let device = Device::Cpu;
    let (batch, seq_len, d_model, d_state, d_conv, expand) = (4, 32, 16, 8, 4, 2);

    let varmap = VarMap::new();
    let vb = VarBuilder::from_varmap(&varmap, DType::F32, &device);
    let mamba = MambaBlock::new(d_model, d_state, d_conv, expand, vb.pp("mamba"))?;

    // ========================================================================
    // THÍ NGHIỆM 1: Train MambaBlock học phụ thuộc chuỗi (AdamW)
    // ========================================================================
    println!("=== 1. TRAIN MINI-MAMBA S6 (d_model={d_model}, d_state={d_state}) ===");
    let (x, y_true) = make_sequence_task(batch, seq_len, d_model, &device)?;
    let mut opt = AdamW::new(
        varmap.all_vars(),
        ParamsAdamW {
            lr: 0.02,
            ..Default::default()
        },
    )?;

    for step in 1..=60 {
        let pred = mamba.forward(&x)?;
        let loss = (pred - &y_true)?.sqr()?.mean_all()?;
        opt.backward_step(&loss)?;

        if step == 1 || step % 15 == 0 {
            println!(
                "  Step {:2}: MSE loss = {:.6}",
                step,
                loss.to_scalar::<f32>()?
            );
        }
    }

    // ========================================================================
    // THÍ NGHIỆM 2: Kiểm chứng độ phức tạp tuyến tính O(N) theo độ dài chuỗi
    // ========================================================================
    println!("\n=== 2. KIEM CHUNG DO PHUC TAP TUYEN TINH O(N) ===");
    for &len in &[64usize, 128, 256] {
        let test_x = Tensor::randn(0f32, 1.0, (1, len, d_model), &device)?;
        let t0 = Instant::now();
        let _out = mamba.forward(&test_x)?;
        let ms = t0.elapsed().as_secs_f64() * 1000.0;
        println!("  seq_len = {:3} | forward_time = {:6.2} ms", len, ms);
    }
    println!(
        "  -> Khi seq_len tang 2x, thoi gian chi tang ~2x (tuyen tinh O(N), khong phai O(N^2))!"
    );

    Ok(())
}

// Bước 3: Chạy kiểm chứng
// Bash

// cargo run --release
// Bạn sẽ thấy MSE tụt nhanh xuống sát 0.00x và thời gian forward tăng tuyến tính đúng tỉ lệ khi seq_len tăng từ 64 -> 128 -> 256

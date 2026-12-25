use burn::backend::{Autodiff, NdArray};
use burn::nn::loss::CrossEntropyLossConfig;
use burn::nn::{Linear, LinearConfig, Relu};
use burn::optim::{AdamConfig, GradientsParams, Optimizer};
use burn::prelude::*;
use burn::tensor::TensorData;

// ============================================================================
// DỰ ÁN 10.1: QUANTIZATION-AWARE TRAINING (QAT) + STE (BURN)
//
// Vấn đề khi nén mô hình FP32 -> INT8:
//   - Nếu chỉ train FP32 rồi ép làm tròn sang INT8 sau (PTQ), sai số làm tròn
//     có thể làm sụt giảm độ chính xác, đặc biệt ở các mô hình nhỏ.
//   - QAT chèn nút "Lượng tử hóa giả" (Fake Quantization) ngay lúc train để
//     mạng nhìn thấy trước sai số INT8 và tự điều chỉnh trọng số thích nghi.
//
// Nút thắt toán học & Straight-Through Estimator (STE):
//   - Phép lượng tử hóa đối xứng (Symmetric INT8, qmax = 127):
//       scale = max(|x|) / 127
//       x_q   = round(clamp(x / scale, -127, 127)) * scale
//   - Hàm `round()` là hàm bậc thang -> đạo hàm bằng 0 hầu như mọi nơi,
//     làm tắt nghẽn backpropagation!
//   - Giải pháp STE:
//       x_ste = x + (x_q - x).detach()
//     -> Lúc Forward : x + x_q - x = x_q  (dùng đúng giá trị đã lượng tử hóa)
//     -> Lúc Backward: d(x_ste)/dx = 1 + 0 = 1 (gradient đi thẳng qua `round`)
// ============================================================================

/// Nút Fake Quantization đối xứng dùng Straight-Through Estimator (STE)
fn fake_quantize_ste<B: Backend, const D: usize>(x: Tensor<B, D>, bits: u32) -> Tensor<B, D> {
    let qmax = ((1i32 << (bits - 1)) - 1) as f32; // INT8 -> 127.0
    let max_abs = x.clone().abs().max().into_scalar().elem::<f32>();
    let scale = (max_abs / qmax).max(1e-8);

    // Lượng tử hóa rồi giải lượng tử hóa về lại miền float
    let x_q = (x.clone() / scale).clamp(-qmax, qmax).round() * scale;

    // Straight-Through Estimator (STE)
    x.clone() + (x_q - x).detach()
}

/// Lớp Linear hỗ trợ QAT: áp FakeQuant + STE cho cả đầu vào (activation) và trọng số (weight)
#[derive(Module, Debug)]
struct QatLinear<B: Backend> {
    linear: Linear<B>,
    bits: u32,
}

impl<B: Backend> QatLinear<B> {
    fn new(in_dim: usize, out_dim: usize, bits: u32, device: &B::Device) -> Self {
        Self {
            linear: LinearConfig::new(in_dim, out_dim).init(device),
            bits,
        }
    }

    /// Forward QAT: y = FakeQuant(x) @ FakeQuant(W) + b
    fn forward(&self, x: Tensor<B, 2>) -> Tensor<B, 2> {
        let x_q = fake_quantize_ste(x, self.bits);
        let w_q = fake_quantize_ste(self.linear.weight.val(), self.bits);
        let out = x_q.matmul(w_q);

        match &self.linear.bias {
            Some(b) => out + b.val().unsqueeze::<2>(),
            None => out,
        }
    }

    /// Xuất trọng số thật sang INT8 (`Vec<i8>`) kèm `scale` để suy luận thuần số nguyên
    fn export_int8(&self) -> Int8Linear {
        let w_tensor = self.linear.weight.val();
        let [in_dim, out_dim] = w_tensor.dims();
        let w_f32: Vec<f32> = w_tensor.into_data().to_vec().unwrap();

        let max_abs = w_f32.iter().fold(0.0f32, |acc, &v| acc.max(v.abs()));
        let w_scale = (max_abs / 127.0).max(1e-8);

        let w_i8: Vec<i8> = w_f32
            .iter()
            .map(|&v| (v / w_scale).round().clamp(-127.0, 127.0) as i8)
            .collect();

        let bias = self
            .linear
            .bias
            .as_ref()
            .map(|b| b.val().into_data().to_vec::<f32>().unwrap())
            .unwrap_or_else(|| vec![0.0; out_dim]);

        Int8Linear {
            in_dim,
            out_dim,
            w_i8,
            w_scale,
            bias,
        }
    }
}

/// Mạng MLP 2 tầng sử dụng QatLinear
#[derive(Module, Debug)]
struct QatMlp<B: Backend> {
    fc1: QatLinear<B>,
    fc2: QatLinear<B>,
    relu: Relu,
}

impl<B: Backend> QatMlp<B> {
    fn new(
        in_dim: usize,
        hidden_dim: usize,
        num_classes: usize,
        bits: u32,
        device: &B::Device,
    ) -> Self {
        Self {
            fc1: QatLinear::new(in_dim, hidden_dim, bits, device),
            fc2: QatLinear::new(hidden_dim, num_classes, bits, device),
            relu: Relu::new(),
        }
    }

    fn forward(&self, x: Tensor<B, 2>) -> Tensor<B, 2> {
        let h = self.relu.forward(self.fc1.forward(x));
        self.fc2.forward(h)
    }
}

// ============================================================================
// SUY LUẬN THUẦN INT8 (PURE INTEGER GEMM: i8 * i8 -> i32 ACCUMULATOR)
// ============================================================================
struct Int8Linear {
    in_dim: usize,
    out_dim: usize,
    w_i8: Vec<i8>, // Lưu dạng [in_dim, out_dim], chỉ tốn 1 byte/trọng số!
    w_scale: f32,
    bias: Vec<f32>,
}

impl Int8Linear {
    fn forward_sample(&self, x_f32: &[f32]) -> Vec<f32> {
        // 1. Lượng tử hóa động (Dynamic Quantization) đầu vào sang i8
        let max_x = x_f32.iter().fold(0.0f32, |acc, &v| acc.max(v.abs()));
        let x_scale = (max_x / 127.0).max(1e-8);
        let x_i8: Vec<i8> = x_f32
            .iter()
            .map(|&v| (v / x_scale).round().clamp(-127.0, 127.0) as i8)
            .collect();

        // 2. Nhân tích lũy thuần số nguyên i8 * i8 -> i32 rồi mới nhân (x_scale * w_scale)
        let combined_scale = x_scale * self.w_scale;
        let mut out = vec![0.0f32; self.out_dim];
        for o in 0..self.out_dim {
            let mut acc: i32 = 0;
            for i in 0..self.in_dim {
                acc += (x_i8[i] as i32) * (self.w_i8[i * self.out_dim + o] as i32);
            }
            out[o] = (acc as f32) * combined_scale + self.bias[o];
        }
        out
    }
}

/// Tạo tập dữ liệu phân loại phi tuyến 4 lớp
fn make_dataset(num_samples: usize, in_dim: usize, seed_offset: usize) -> (Vec<f32>, Vec<i64>) {
    let mut x_data = Vec::with_capacity(num_samples * in_dim);
    let mut y_data = Vec::with_capacity(num_samples);

    for i in 0..num_samples {
        let mut f = vec![0.0f32; in_dim];
        for d in 0..in_dim {
            f[d] = (((i + seed_offset) * 37 + d * 19 + 7) % 200) as f32 / 100.0 - 1.0;
        }
        let scores = [
            f[0] * f[1] + 0.5 * f[2].sin(),
            f[3] * f[3] - f[4] * f[5],
            (f[6] + f[7]).cos() - 0.3 * f[0],
            f[1] * f[4] + f[2] * f[6],
        ];
        let label = scores
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.partial_cmp(b.1).unwrap())
            .map(|(idx, _)| idx as i64)
            .unwrap();

        x_data.extend_from_slice(&f);
        y_data.push(label);
    }
    (x_data, y_data)
}

fn main() {
    type MyBackend = Autodiff<NdArray<f32>>;
    let device = Default::default();

    let (in_dim, hidden_dim, num_classes, bits) = (8, 32, 4, 8u32);
    let (x_tr_vec, y_tr_vec) = make_dataset(160, in_dim, 0);
    let (x_val_vec, y_val_vec) = make_dataset(80, in_dim, 1000);

    let x_train =
        Tensor::<MyBackend, 2>::from_data(TensorData::new(x_tr_vec, [160, in_dim]), &device);
    let y_train = Tensor::<MyBackend, 1, Int>::from_data(TensorData::new(y_tr_vec, [160]), &device);
    let x_val = Tensor::<MyBackend, 2>::from_data(
        TensorData::new(x_val_vec.clone(), [80, in_dim]),
        &device,
    );
    let y_val =
        Tensor::<MyBackend, 1, Int>::from_data(TensorData::new(y_val_vec.clone(), [80]), &device);

    let ce_loss = CrossEntropyLossConfig::new().init(&device);

    // ========================================================================
    // 1. HUẤN LUYỆN QAT (INT8 FAKE QUANTIZATION + STE)
    // ========================================================================
    println!("=== 1. TRAIN QAT MLP (INT{bits} FAKE QUANTIZER + STE) ===");
    let mut model = QatMlp::<MyBackend>::new(in_dim, hidden_dim, num_classes, bits, &device);
    let mut optim = AdamConfig::new().init();

    for step in 1..=150 {
        let logits = model.forward(x_train.clone());
        let loss = ce_loss.forward(logits, y_train.clone());
        let grads = GradientsParams::from_grads(loss.backward(), &model);
        model = optim.step(0.015, model, grads);

        if step == 1 || step % 50 == 0 {
            println!("  Step {:3}: QAT CE loss = {:.5}", step, loss.into_scalar());
        }
    }

    let qat_logits = model.forward(x_val);
    let qat_acc = qat_logits
        .argmax(1)
        .reshape([80])
        .equal(y_val)
        .float()
        .mean()
        .into_scalar()
        * 100.0;

    // ========================================================================
    // 2. XUẤT TRỌNG SỐ INT8 THẬT & CHẠY SUY LUẬN THUẦN SỐ NGUYÊN (i8 * i8 -> i32)
    // ========================================================================
    let l1_i8 = model.fc1.export_int8();
    let l2_i8 = model.fc2.export_int8();

    let mut correct_i8 = 0usize;
    for i in 0..80 {
        let sample = &x_val_vec[i * in_dim..(i + 1) * in_dim];
        let mut h = l1_i8.forward_sample(sample);
        for v in &mut h {
            *v = v.max(0.0); // ReLU
        }
        let logits = l2_i8.forward_sample(&h);
        let pred = logits
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.partial_cmp(b.1).unwrap())
            .map(|(idx, _)| idx as i64)
            .unwrap();
        if pred == y_val_vec[i] {
            correct_i8 += 1;
        }
    }
    let int8_acc = (correct_i8 as f32 / 80.0) * 100.0;

    let total_weights = l1_i8.w_i8.len() + l2_i8.w_i8.len();
    let fp32_bytes = total_weights * 4;
    let int8_bytes = total_weights; // 1 byte / trọng số

    println!("\n=== 2. KET QUA NEN MO HINH & SUY LUAN THUAN INT8 ===");
    println!("  QAT Fake-Quant Val Accuracy : {:5.1}%", qat_acc);
    println!("  Pure INT8 GEMM Val Accuracy : {:5.1}%", int8_acc);
    println!(
        "  Dung luong trong so         : {} bytes (FP32) -> {} bytes (INT8) [Giam 4.0x]",
        fp32_bytes, int8_bytes
    );
}

// Bước 3: Chạy kiểm chứng
// Bash

// cargo run --release
// Bạn sẽ thấy QAT CE loss giảm mượt (chứng tỏ gradient đi thẳng qua nút round() nhờ STE), độ chính xác của Pure INT8 GEMM (i8 * i8 -> i32) khớp sát với bản QAT, và dung lượng trọng số giảm đúng 4.0x.

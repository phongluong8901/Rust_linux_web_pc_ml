use burn::backend::{Autodiff, NdArray};
use burn::nn::{Linear, LinearConfig};
use burn::optim::{AdamConfig, GradientsParams, Optimizer};
use burn::prelude::*;
use burn::tensor::activation::{sigmoid, tanh};
use burn::tensor::TensorData;

// ============================================================================
// DỰ ÁN 3.1: TỰ CÀI ĐẶT LSTM & GRU SEQ2SEQ (BURN)
//
// Tại sao RNN thuần bị quên ngữ cảnh dài?
//   - RNN thuần cập nhật h_t = tanh(W * [x_t, h_{t-1}]). Khi chuỗi dài, đạo hàm
//     nhân lặp liên tục qua tanh' <= 1 gây tiêu biến gradient (vanishing gradient).
//
// 1. LSTM (Long Short-Term Memory) giải quyết bằng 2 trạng thái (h_t, c_t):
//    - Cell state `c_t` đóng vai trò "băng chuyền trí nhớ dài hạn" ít bị bóp méo.
//    - 4 cổng điều tiết dòng thông tin trên [x_t, h_{t-1}]:
//        f_t = sigmoid(W_f * [x_t, h_{t-1}])  (Forget Gate: giữ lại bao nhiêu ký ức cũ)
//        i_t = sigmoid(W_i * [x_t, h_{t-1}])  (Input Gate: nạp thêm bao nhiêu tin mới)
//        g_t = tanh(W_g * [x_t, h_{t-1}])     (Candidate: nội dung thông tin mới)
//        o_t = sigmoid(W_o * [x_t, h_{t-1}])  (Output Gate: xuất bao nhiêu ra h_t)
//    - Cập nhật:
//        c_t = f_t * c_{t-1} + i_t * g_t      (phép cộng giúp gradient chảy thẳng!)
//        h_t = o_t * tanh(c_t)
//
// 2. GRU (Gated Recurrent Unit) rút gọn chỉ còn 1 trạng thái `h_t` và 2 cổng:
//        r_t = sigmoid(W_r * [x_t, h_{t-1}])  (Reset Gate: quên bao nhiêu quá khứ khi tính n_t)
//        z_t = sigmoid(W_z * [x_t, h_{t-1}])  (Update Gate: gộp vai trò Forget + Input)
//        n_t = tanh(W_n * [x_t, r_t * h_{t-1}])
//        h_t = (1 - z_t) * h_{t-1} + z_t * n_t
// ============================================================================

/// Tế bào LSTM tự viết từ con số 0
/// Tối ưu thực tế: Gộp 4 ma trận cổng (f, i, g, o) thành 1 lớp Linear duy nhất
/// kích thước `(in_dim + hidden_dim) -> (4 * hidden_dim)` rồi cắt làm 4 phần.
#[derive(Module, Debug)]
struct CustomLstmCell<B: Backend> {
    gates: Linear<B>,
    hidden_size: usize,
}

impl<B: Backend> CustomLstmCell<B> {
    fn new(input_size: usize, hidden_size: usize, device: &B::Device) -> Self {
        let gates = LinearConfig::new(input_size + hidden_size, 4 * hidden_size).init(device);
        Self { gates, hidden_size }
    }

    /// Chạy đúng 1 bước thời gian t: nhận (x_t, h_{t-1}, c_{t-1}) -> trả về (h_t, c_t)
    fn forward(
        &self,
        x_t: Tensor<B, 2>,
        h_prev: Tensor<B, 2>,
        c_prev: Tensor<B, 2>,
    ) -> (Tensor<B, 2>, Tensor<B, 2>) {
        let [b, _] = x_t.dims();
        let h = self.hidden_size;

        // Nối đầu vào hiện tại và trạng thái ẩn bước trước: [B, in_dim + H]
        let combined = Tensor::cat(vec![x_t, h_prev], 1);
        // Tính đồng thời cả 4 cổng trong 1 phép nhân ma trận: [B, 4 * H]
        let all_gates = self.gates.forward(combined);

        // Tách riêng từng cổng theo chiều cột (dim = 1)
        let f_gate = sigmoid(all_gates.clone().slice([0..b, 0..h])); // Forget Gate
        let i_gate = sigmoid(all_gates.clone().slice([0..b, h..(2 * h)])); // Input Gate
        let g_cand = tanh(all_gates.clone().slice([0..b, (2 * h)..(3 * h)])); // Candidate Cell
        let o_gate = sigmoid(all_gates.slice([0..b, (3 * h)..(4 * h)])); // Output Gate

        // Cập nhật Cell State (băng chuyền cộng) và Hidden State
        let c_t = f_gate * c_prev + i_gate * g_cand;
        let h_t = o_gate * tanh(c_t.clone());
        (h_t, c_t)
    }
}

/// Tế bào GRU tự viết từ con số 0 (ít tham số hơn LSTM ~25%, không có Cell State riêng)
#[derive(Module, Debug)]
struct CustomGruCell<B: Backend> {
    gates_rz: Linear<B>, // Tính chung Reset Gate (r) và Update Gate (z) -> 2 * H
    gate_n: Linear<B>,   // Tính ứng viên ẩn mới (n) sau khi đã áp Reset Gate -> H
    hidden_size: usize,
}

impl<B: Backend> CustomGruCell<B> {
    fn new(input_size: usize, hidden_size: usize, device: &B::Device) -> Self {
        let gates_rz = LinearConfig::new(input_size + hidden_size, 2 * hidden_size).init(device);
        let gate_n = LinearConfig::new(input_size + hidden_size, hidden_size).init(device);
        Self {
            gates_rz,
            gate_n,
            hidden_size,
        }
    }

    /// Chạy 1 bước thời gian t: nhận (x_t, h_{t-1}) -> trả về h_t
    fn forward(&self, x_t: Tensor<B, 2>, h_prev: Tensor<B, 2>) -> Tensor<B, 2> {
        let [b, _] = x_t.dims();
        let h = self.hidden_size;

        // Bước 1: Tính đồng thời Reset Gate (r_t) và Update Gate (z_t)
        let combined = Tensor::cat(vec![x_t.clone(), h_prev.clone()], 1);
        let rz = self.gates_rz.forward(combined);
        let r_t = sigmoid(rz.clone().slice([0..b, 0..h]));
        let z_t = sigmoid(rz.slice([0..b, h..(2 * h)]));

        // Bước 2: Dùng Reset Gate lọc bớt h_{t-1} trước khi tính ứng viên mới n_t
        let reset_h = r_t * h_prev.clone();
        let n_t = tanh(self.gate_n.forward(Tensor::cat(vec![x_t, reset_h], 1)));

        // Bước 3: Nội suy tuyến tính giữa ký ức cũ h_{t-1} và thông tin mới n_t
        let one_minus_z = Tensor::ones_like(&z_t) - z_t.clone();
        one_minus_z * h_prev + z_t * n_t
    }
}

// ============================================================================
// KIẾN TRÚC SEQ2SEQ (ENCODER - DECODER) CHO DỰ BÁO CHUỖI ĐA BƯỚC
//   - Encoder đọc toàn bộ chuỗi quá khứ [B, T_in, 1] và nén ngữ cảnh vào (h, c).
//   - Decoder nhận ngữ cảnh đó làm trạng thái khởi tạo, rồi sinh tự hồi quy
//     (autoregressive) từng bước tương lai: lấy đầu ra bước t-1 làm đầu vào bước t.
// ============================================================================

#[derive(Module, Debug)]
struct LstmSeq2Seq<B: Backend> {
    encoder: CustomLstmCell<B>,
    decoder: CustomLstmCell<B>,
    head: Linear<B>, // Chiếu vector ẩn H -> 1 giá trị dự báo
    hidden_size: usize,
}

impl<B: Backend> LstmSeq2Seq<B> {
    fn new(hidden_size: usize, device: &B::Device) -> Self {
        Self {
            encoder: CustomLstmCell::new(1, hidden_size, device),
            decoder: CustomLstmCell::new(1, hidden_size, device),
            head: LinearConfig::new(hidden_size, 1).init(device),
            hidden_size,
        }
    }

    fn forward(&self, src: Tensor<B, 3>, pred_len: usize) -> Tensor<B, 3> {
        let [b, src_len, _] = src.dims();
        let device = src.device();

        // Khởi tạo trạng thái ẩn ban đầu = 0
        let mut h = Tensor::zeros([b, self.hidden_size], &device);
        let mut c = Tensor::zeros([b, self.hidden_size], &device);

        // 1. ENCODER: Đọc lần lượt từng bước trong chuỗi quá khứ
        for t in 0..src_len {
            let x_t = src.clone().slice([0..b, t..(t + 1), 0..1]).reshape([b, 1]);
            (h, c) = self.encoder.forward(x_t, h, c);
        }

        // 2. DECODER: Điểm mồi đầu tiên là giá trị cuối cùng của chuỗi quá khứ
        let mut dec_in = src
            .slice([0..b, (src_len - 1)..src_len, 0..1])
            .reshape([b, 1]);
        let mut outputs = Vec::with_capacity(pred_len);

        for _ in 0..pred_len {
            (h, c) = self.decoder.forward(dec_in, h, c);
            let y_hat = self.head.forward(h.clone()); // [B, 1]
            outputs.push(y_hat.clone().reshape([b, 1, 1]));
            // Tự hồi quy: lấy chính giá trị vừa dự đoán đưa vào bước tiếp theo
            dec_in = y_hat;
        }

        Tensor::cat(outputs, 1) // [B, pred_len, 1]
    }
}

#[derive(Module, Debug)]
struct GruSeq2Seq<B: Backend> {
    encoder: CustomGruCell<B>,
    decoder: CustomGruCell<B>,
    head: Linear<B>,
    hidden_size: usize,
}

impl<B: Backend> GruSeq2Seq<B> {
    fn new(hidden_size: usize, device: &B::Device) -> Self {
        Self {
            encoder: CustomGruCell::new(1, hidden_size, device),
            decoder: CustomGruCell::new(1, hidden_size, device),
            head: LinearConfig::new(hidden_size, 1).init(device),
            hidden_size,
        }
    }

    fn forward(&self, src: Tensor<B, 3>, pred_len: usize) -> Tensor<B, 3> {
        let [b, src_len, _] = src.dims();
        let device = src.device();
        let mut h = Tensor::zeros([b, self.hidden_size], &device);

        // 1. ENCODER
        for t in 0..src_len {
            let x_t = src.clone().slice([0..b, t..(t + 1), 0..1]).reshape([b, 1]);
            h = self.encoder.forward(x_t, h);
        }

        // 2. DECODER
        let mut dec_in = src
            .slice([0..b, (src_len - 1)..src_len, 0..1])
            .reshape([b, 1]);
        let mut outputs = Vec::with_capacity(pred_len);

        for _ in 0..pred_len {
            h = self.decoder.forward(dec_in, h);
            let y_hat = self.head.forward(h.clone());
            outputs.push(y_hat.clone().reshape([b, 1, 1]));
            dec_in = y_hat;
        }

        Tensor::cat(outputs, 1)
    }
}

/// Tạo batch chuỗi sóng tổng hợp: y(t) = sin(0.35*t + phase) + 0.4*cos(0.7*t + phase)
/// Mỗi mẫu trong batch có pha lệch khác nhau -> mạng buộc phải học quy luật sóng
/// thay vì học thuộc lòng 1 dãy số cố định.
fn make_wave_batch<B: Backend>(
    batch_size: usize,
    src_len: usize,
    pred_len: usize,
    device: &B::Device,
) -> (Tensor<B, 3>, Tensor<B, 3>) {
    let mut src_data = Vec::with_capacity(batch_size * src_len);
    let mut tgt_data = Vec::with_capacity(batch_size * pred_len);

    for b in 0..batch_size {
        let phase = (b as f32) * 0.45;
        for t in 0..(src_len + pred_len) {
            let tf = t as f32;
            let val = (0.35 * tf + phase).sin() + 0.4 * (0.7 * tf + phase).cos();
            if t < src_len {
                src_data.push(val);
            } else {
                tgt_data.push(val);
            }
        }
    }

    let src = Tensor::from_data(TensorData::new(src_data, [batch_size, src_len, 1]), device);
    let tgt = Tensor::from_data(TensorData::new(tgt_data, [batch_size, pred_len, 1]), device);
    (src, tgt)
}

fn fmt_vec(vals: &[f32]) -> String {
    vals.iter()
        .map(|v| format!("{:+.3}", v))
        .collect::<Vec<_>>()
        .join(", ")
}

fn main() {
    type MyBackend = Autodiff<NdArray<f32>>;
    let device = Default::default();

    let (batch_size, src_len, pred_len, hidden_size) = (16, 12, 6, 24);
    let (src, tgt) = make_wave_batch::<MyBackend>(batch_size, src_len, pred_len, &device);

    // ========================================================================
    // 1. TRAIN LSTM SEQ2SEQ
    // ========================================================================
    println!("=== 1. TRAIN CUSTOM LSTM SEQ2SEQ (hidden = {hidden_size}) ===");
    let mut lstm = LstmSeq2Seq::<MyBackend>::new(hidden_size, &device);
    let mut opt_lstm = AdamConfig::new().init();

    for step in 1..=120 {
        let pred = lstm.forward(src.clone(), pred_len);
        let loss = (pred - tgt.clone()).powf_scalar(2.0).mean();
        let grads = GradientsParams::from_grads(loss.backward(), &lstm);
        lstm = opt_lstm.step(0.015, lstm, grads);

        if step == 1 || step % 40 == 0 {
            println!("  Step {:3}: MSE loss = {:.6}", step, loss.into_scalar());
        }
    }

    // ========================================================================
    // 2. TRAIN GRU SEQ2SEQ TRÊN CÙNG TẬP DỮ LIỆU
    // ========================================================================
    println!("\n=== 2. TRAIN CUSTOM GRU SEQ2SEQ (hidden = {hidden_size}) ===");
    let mut gru = GruSeq2Seq::<MyBackend>::new(hidden_size, &device);
    let mut opt_gru = AdamConfig::new().init();

    for step in 1..=120 {
        let pred = gru.forward(src.clone(), pred_len);
        let loss = (pred - tgt.clone()).powf_scalar(2.0).mean();
        let grads = GradientsParams::from_grads(loss.backward(), &gru);
        gru = opt_gru.step(0.015, gru, grads);

        if step == 1 || step % 40 == 0 {
            println!("  Step {:3}: MSE loss = {:.6}", step, loss.into_scalar());
        }
    }

    // ========================================================================
    // 3. KIỂM THỬ DỰ BÁO TRÊN MẪU ĐẦU TIÊN (6 BƯỚC TƯƠNG LAI)
    // ========================================================================
    let lstm_out: Vec<f32> = lstm
        .forward(src.clone(), pred_len)
        .slice([0..1, 0..pred_len, 0..1])
        .into_data()
        .to_vec()
        .unwrap();
    let gru_out: Vec<f32> = gru
        .forward(src, pred_len)
        .slice([0..1, 0..pred_len, 0..1])
        .into_data()
        .to_vec()
        .unwrap();
    let truth: Vec<f32> = tgt
        .slice([0..1, 0..pred_len, 0..1])
        .into_data()
        .to_vec()
        .unwrap();

    println!("\n=== 3. SO SANH DU BAO 6 BUOC TUONG LAI (MAU #0) ===");
    println!("  Ground Truth : [{}]", fmt_vec(&truth));
    println!("  LSTM Predict : [{}]", fmt_vec(&lstm_out));
    println!("  GRU  Predict : [{}]", fmt_vec(&gru_out));
}

// Bước 3: Chạy kiểm chứng
// Bash

// cargo run --release

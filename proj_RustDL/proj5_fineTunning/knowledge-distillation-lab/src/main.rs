use burn::backend::{Autodiff, NdArray};
use burn::nn::loss::CrossEntropyLossConfig;
use burn::nn::{Linear, LinearConfig, Relu};
use burn::optim::{AdamConfig, GradientsParams, Optimizer};
use burn::prelude::*;
use burn::tensor::activation::{log_softmax, softmax};
use burn::tensor::TensorData;

// ============================================================================
// DỰ ÁN 5.3: KNOWLEDGE DISTILLATION LAB (KL DIVERGENCE + TEMPERATURE - BURN)
//
// Tại sao Student học từ Teacher tốt hơn học trực tiếp từ nhãn cứng (one-hot)?
//   - Nhãn cứng chỉ cho biết: "Ảnh này là Chó [0, 1, 0, 0]".
//   - Soft Logits của Teacher (khi làm mềm bằng nhiệt độ T > 1) mang theo
//     "Dark Knowledge" (tri thức ẩn): "70% Chó, 22% Mèo, 7% Cáo, 1% Xe tải"
//     -> Giúp mạng Student nhỏ nắm được cấu trúc tương đồng giữa các lớp!
//
// Công thức hàm mất mát chưng cất (Hinton et al., 2015):
//   p_T     = softmax(z_teacher / T)
//   log_p_T = log_softmax(z_teacher / T)
//   log_p_S = log_softmax(z_student / T)
//   L_KL    = mean_batch( sum_class( p_T * (log_p_T - log_p_S) ) )
//   L_total = alpha * (T^2) * L_KL + (1 - alpha) * CE(z_student, y_true)
//
// Lưu ý hệ số `T^2`: Vì chia logits cho T làm độ lớn gradient của nhánh mềm
// giảm đi 1/(T^2), ta phải nhân ngược lại với T^2 để cân bằng gradient giữa
// nhánh mềm (KL) và nhánh cứng (CE).
// ============================================================================

/// Mạng Teacher lớn (3 lớp Linear, hidden = 128) -> ~18,000 tham số
#[derive(Module, Debug)]
struct TeacherNet<B: Backend> {
    fc1: Linear<B>,
    fc2: Linear<B>,
    fc3: Linear<B>,
    relu: Relu,
}

impl<B: Backend> TeacherNet<B> {
    fn new(in_dim: usize, num_classes: usize, device: &B::Device) -> Self {
        Self {
            fc1: LinearConfig::new(in_dim, 128).init(device),
            fc2: LinearConfig::new(128, 128).init(device),
            fc3: LinearConfig::new(128, num_classes).init(device),
            relu: Relu::new(),
        }
    }

    fn forward(&self, x: Tensor<B, 2>) -> Tensor<B, 2> {
        let h = self.relu.forward(self.fc1.forward(x));
        let h = self.relu.forward(self.fc2.forward(h));
        self.fc3.forward(h)
    }
}

/// Mạng Student siêu nhỏ (2 lớp Linear, hidden = 12) -> chỉ ~160 tham số (~110x nhỏ hơn Teacher!)
#[derive(Module, Debug)]
struct StudentNet<B: Backend> {
    fc1: Linear<B>,
    fc2: Linear<B>,
    relu: Relu,
}

impl<B: Backend> StudentNet<B> {
    fn new(in_dim: usize, num_classes: usize, device: &B::Device) -> Self {
        Self {
            fc1: LinearConfig::new(in_dim, 12).init(device),
            fc2: LinearConfig::new(12, num_classes).init(device),
            relu: Relu::new(),
        }
    }

    fn forward(&self, x: Tensor<B, 2>) -> Tensor<B, 2> {
        let h = self.relu.forward(self.fc1.forward(x));
        self.fc2.forward(h)
    }
}

/// Tính hàm mất mát chưng cất: alpha * T^2 * KL(Teacher || Student) + (1 - alpha) * CE(Student, y)
fn distillation_loss<B: Backend>(
    student_logits: Tensor<B, 2>,
    teacher_logits: Tensor<B, 2>,
    targets: Tensor<B, 1, Int>,
    temperature: f32,
    alpha: f32,
    ce_loss: &burn::nn::loss::CrossEntropyLoss<B>,
) -> Tensor<B, 1> {
    // 1. Nhánh Soft Target (KL Divergence ở nhiệt độ T)
    //    Lưu ý: teacher_logits đã được .detach() để không lan truyền ngược vào Teacher
    let t_scaled = teacher_logits / temperature;
    let s_scaled = student_logits.clone() / temperature;

    let p_t = softmax(t_scaled.clone(), 1);
    let log_p_t = log_softmax(t_scaled, 1);
    let log_p_s = log_softmax(s_scaled, 1);

    // KL(P_T || P_S) = sum_c P_T(c) * (log P_T(c) - log P_S(c))
    let kl = (p_t * (log_p_t - log_p_s)).sum_dim(1).mean();
    let soft_loss = kl * (temperature * temperature);

    // 2. Nhánh Hard Target (Cross-Entropy với nhãn thật ở T = 1)
    let hard_loss = ce_loss.forward(student_logits, targets);

    soft_loss * alpha + hard_loss * (1.0 - alpha)
}

/// Tính độ chính xác phân loại (Accuracy %)
fn accuracy<B: Backend>(logits: Tensor<B, 2>, targets: Tensor<B, 1, Int>) -> f32 {
    let n = targets.dims()[0];
    let preds = logits.argmax(1).reshape([n]);
    preds
        .equal(targets)
        .float()
        .mean()
        .into_scalar()
        .elem::<f32>()
        * 100.0
}

/// Tạo tập dữ liệu phân loại phi tuyến 4 lớp (tái lập được, không cần file ngoài)
fn make_dataset<B: Backend>(
    num_samples: usize,
    in_dim: usize,
    seed_offset: usize,
    device: &B::Device,
) -> (Tensor<B, 2>, Tensor<B, 1, Int>) {
    let mut x_data = Vec::with_capacity(num_samples * in_dim);
    let mut y_data = Vec::with_capacity(num_samples);

    for i in 0..num_samples {
        let mut feat = vec![0.0f32; in_dim];
        for d in 0..in_dim {
            let v = (((i + seed_offset) * 37 + d * 19 + 7) % 200) as f32 / 100.0 - 1.0;
            feat[d] = v;
        }
        // Quy luật phi tuyến phức tạp phụ thuộc nhiều cặp đặc trưng
        let s0 = feat[0] * feat[1] + 0.5 * feat[2].sin();
        let s1 = feat[3] * feat[3] - feat[4] * feat[5];
        let s2 = (feat[6] + feat[7]).cos() - 0.3 * feat[0];
        let s3 = feat[1] * feat[4] + feat[2] * feat[6];

        let scores = [s0, s1, s2, s3];
        let label = scores
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.partial_cmp(b.1).unwrap())
            .map(|(idx, _)| idx as i64)
            .unwrap();

        x_data.extend_from_slice(&feat);
        y_data.push(label);
    }

    let x = Tensor::from_data(TensorData::new(x_data, [num_samples, in_dim]), device);
    let y = Tensor::from_data(TensorData::new(y_data, [num_samples]), device);
    (x, y)
}

fn main() {
    type MyBackend = Autodiff<NdArray<f32>>;
    let device = Default::default();

    let (in_dim, num_classes) = (8, 4);
    let (x_train, y_train) = make_dataset::<MyBackend>(160, in_dim, 0, &device);
    let (x_val, y_val) = make_dataset::<MyBackend>(80, in_dim, 1000, &device);
    let ce_loss = CrossEntropyLossConfig::new().init(&device);

    // ========================================================================
    // BƯỚC 1: HUẤN LUYỆN MÔ HÌNH TEACHER LỚN (8 -> 128 -> 128 -> 4)
    // ========================================================================
    println!("=== 1. TRAIN TEACHER NET (~18,000 tham so) ===");
    let mut teacher = TeacherNet::<MyBackend>::new(in_dim, num_classes, &device);
    let mut opt_t = AdamConfig::new().init();

    for step in 1..=150 {
        let logits = teacher.forward(x_train.clone());
        let loss = ce_loss.forward(logits, y_train.clone());
        let grads = GradientsParams::from_grads(loss.backward(), &teacher);
        teacher = opt_t.step(0.01, teacher, grads);

        if step == 1 || step == 150 {
            println!("  Step {:3}: CE loss = {:.5}", step, loss.into_scalar());
        }
    }
    let teacher_val_acc = accuracy(teacher.forward(x_val.clone()), y_val.clone());
    println!("  -> Teacher Val Accuracy: {:.1}%\n", teacher_val_acc);

    // ========================================================================
    // BƯỚC 2: TRAIN STUDENT BASELINE (CHỈ HỌC NHÃN CỨNG, KHÔNG CHƯNG CẤT)
    // ========================================================================
    println!("=== 2. TRAIN STUDENT BASELINE (~160 tham so, chi Hard Labels) ===");
    let mut student_base = StudentNet::<MyBackend>::new(in_dim, num_classes, &device);
    let mut opt_sb = AdamConfig::new().init();

    for step in 1..=150 {
        let logits = student_base.forward(x_train.clone());
        let loss = ce_loss.forward(logits, y_train.clone());
        let grads = GradientsParams::from_grads(loss.backward(), &student_base);
        student_base = opt_sb.step(0.015, student_base, grads);

        if step == 1 || step == 150 {
            println!("  Step {:3}: CE loss = {:.5}", step, loss.into_scalar());
        }
    }
    let base_val_acc = accuracy(student_base.forward(x_val.clone()), y_val.clone());
    println!("  -> Student Baseline Val Accuracy: {:.1}%\n", base_val_acc);

    // ========================================================================
    // BƯỚC 3: TRAIN STUDENT DISTILLED (CHƯNG CẤT TỪ TEACHER VỚI T=4.0, alpha=0.7)
    // ========================================================================
    let (temp, alpha) = (4.0, 0.7);
    println!("=== 3. TRAIN STUDENT DISTILLED (KL + T={temp}, alpha={alpha}) ===");
    let mut student_kd = StudentNet::<MyBackend>::new(in_dim, num_classes, &device);
    let mut opt_kd = AdamConfig::new().init();

    // Tính sẵn soft logits của Teacher 1 lần và detach khỏi đồ thị Autograd
    let teacher_logits = teacher.forward(x_train.clone()).detach();

    for step in 1..=150 {
        let s_logits = student_kd.forward(x_train.clone());
        let loss = distillation_loss(
            s_logits,
            teacher_logits.clone(),
            y_train.clone(),
            temp,
            alpha,
            &ce_loss,
        );
        let grads = GradientsParams::from_grads(loss.backward(), &student_kd);
        student_kd = opt_kd.step(0.015, student_kd, grads);

        if step == 1 || step == 150 {
            println!("  Step {:3}: KD loss = {:.5}", step, loss.into_scalar());
        }
    }
    let kd_val_acc = accuracy(student_kd.forward(x_val), y_val);
    println!("  -> Student Distilled Val Accuracy: {:.1}%\n", kd_val_acc);

    println!("=== TONG KET CHUNG CAT TRI THUC ===");
    println!("  Teacher   (~18,000 params) : {:.1}%", teacher_val_acc);
    println!("  Student   (Baseline)       : {:.1}%", base_val_acc);
    println!("  Student   (Distilled)      : {:.1}%", kd_val_acc);
}

// Bước 3: Chạy kiểm chứng
// Bash

// cargo run --release

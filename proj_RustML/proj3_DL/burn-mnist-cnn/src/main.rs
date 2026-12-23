// Sang Bước 2 (bước cuối của burn-mnist-cnn): hoàn thiện vòng lặp huấn luyện Mini-Batch với bộ tối ưu Adam, đánh giá Accuracy trên tập Test, và gắn công tắc chuyển đổi Backend CPU (NdArray) $\leftrightarrow$ GPU (Wgpu) qua Cargo feature mà không sửa 1 dòng code nào của mạng CNN.

// Trước khi đọc code, bạn chỉ cần nắm 3 ý mới của Bước 2:

// Cách cập nhật trọng số trong Burn (khác PyTorch một chút):
// Trong Burn, model tuân theo quy tắc sở hữu (ownership) của Rust: khi gọi model = optim.step(lr, model, grads), optimizer sẽ nhận quyền sở hữu model cũ, cộng trừ gradient vào toàn bộ trọng số rồi trả về model mới.
// Dữ liệu ảnh 28×28 (10 lớp 0..9) sinh tự động 100% offline:
// Thay vì tải file MNIST từ mạng (dễ lỗi mạng/link hỏng), ta tự vẽ 10 mẫu hình học đặc trưng trên lưới ảnh 28 × 28 (vạch ngang, dọc, chéo, khung vuông, chữ thập...) kèm nhiễu ngẫu nhiên — đủ để mạng CNN học các bộ lọc tích chập (edge/shape filters) và đạt Accuracy $> 95\%$ chỉ sau vài giây.
// Chuyển đổi CPU $\leftrightarrow$ GPU bằng 1 cờ biên dịch:
// Chạy mặc định trên CPU: cargo run --release
// Chạy trên GPU (Vulkan / DirectX 12 / Metal): cargo run --release --no-default-features --features gpu

use burn::module::Module;
use burn::nn::conv::{Conv2d, Conv2dConfig};
use burn::nn::loss::CrossEntropyLossConfig;
use burn::nn::pool::{MaxPool2d, MaxPool2dConfig};
use burn::nn::{Linear, LinearConfig, PaddingConfig2d, Relu};
use burn::optim::{AdamConfig, GradientsParams, Optimizer}; // [M] Bộ tối ưu Adam
use burn::tensor::backend::Backend;
use burn::tensor::{Int, Tensor, TensorData}; // [M] TensorData để nạp mảng Vec -> Tensor
use std::time::Instant;

// =========================================================================
// PHẦN 1: CÔNG TẮC CHỌN BACKEND (CHỈ ĐỔI ĐÚNG 1 CHỖ NÀY CHO CẢ PROJECT!)
// =========================================================================
#[cfg(feature = "gpu")]
type MyBackend = burn::backend::Autodiff<burn::backend::Wgpu<f32, i32>>;

#[cfg(not(feature = "gpu"))]
type MyBackend = burn::backend::Autodiff<burn::backend::NdArray<f32>>;

// =========================================================================
// PHẦN 2: KIẾN TRÚC MẠNG CNN (GIỮ NGUYÊN 100% TỪ BƯỚC 1 - ĐỘC LẬP BACKEND)
// =========================================================================
#[derive(Module, Debug)]
pub struct MnistCnn<B: Backend> {
    conv1: Conv2d<B>,
    conv2: Conv2d<B>,
    pool: MaxPool2d,
    activation: Relu,
    fc1: Linear<B>,
    fc2: Linear<B>,
}

impl<B: Backend> MnistCnn<B> {
    pub fn new(device: &B::Device) -> Self {
        let conv1 = Conv2dConfig::new([1, 8], [3, 3])
            .with_padding(PaddingConfig2d::Same)
            .init(device);
        let conv2 = Conv2dConfig::new([8, 16], [3, 3])
            .with_padding(PaddingConfig2d::Same)
            .init(device);
        let pool = MaxPool2dConfig::new([2, 2]).with_strides([2, 2]).init();
        let fc1 = LinearConfig::new(16 * 7 * 7, 64).init(device);
        let fc2 = LinearConfig::new(64, 10).init(device);

        Self {
            conv1,
            conv2,
            pool,
            activation: Relu::new(),
            fc1,
            fc2,
        }
    }

    pub fn forward(&self, images: Tensor<B, 4>) -> Tensor<B, 2> {
        let [batch_size, _, _, _] = images.dims();
        let x = self
            .pool
            .forward(self.activation.forward(self.conv1.forward(images)));
        let x = self
            .pool
            .forward(self.activation.forward(self.conv2.forward(x)));
        let x = x.reshape([batch_size, 16 * 7 * 7]);
        let x = self.activation.forward(self.fc1.forward(x));
        self.fc2.forward(x)
    }
}

// =========================================================================
// PHẦN 3: [M] SINH BỘ ẢNH 28x28 (10 LỚP 0..9) + NHIỄU ĐỂ HUẤN LUYỆN OFFLINE
// Mỗi lớp 0..9 có một hình dạng đặc trưng riêng trên lưới 28x28 (kèm dịch chuyển
// vị trí nhẹ + nhiễu nền) để mạng CNN thực sự phải học đặc trưng không gian!
// =========================================================================
struct SyntheticMnist {
    // Mảng phẳng chứa N ảnh: mỗi ảnh = 28 * 28 = 784 pixel (f32 trong [0.0, 1.0])
    images: Vec<f32>,
    // Nhãn lớp tương ứng (0..9)
    labels: Vec<i64>,
    n_samples: usize,
}

impl SyntheticMnist {
    fn generate(n_samples: usize, seed: u64) -> Self {
        let mut images = Vec::with_capacity(n_samples * 28 * 28);
        let mut labels = Vec::with_capacity(n_samples);
        let mut rng_state = seed;

        // Bộ sinh số ngẫu nhiên XorShift64 nhỏ gọn (không cần cài thêm crate `rand`)
        let mut next_f32 = || -> f32 {
            rng_state ^= rng_state << 13;
            rng_state ^= rng_state >> 7;
            rng_state ^= rng_state << 17;
            (rng_state as f32) / (u64::MAX as f32) // Trả về số trong [0.0, 1.0]
        };

        for i in 0..n_samples {
            let class_id = (i % 10) as i64;
            labels.push(class_id);

            // Dịch chuyển tâm hình vẽ ngẫu nhiên (-2..+2 pixel) để chống CNN học vẹt vị trí
            let dx = ((next_f32() * 5.0) as isize) - 2;
            let dy = ((next_f32() * 5.0) as isize) - 2;

            for r in 0..28isize {
                for c in 0..28isize {
                    let rr = r - dy;
                    let cc = c - dx;

                    // Vẽ 10 mẫu hình học khác nhau tương ứng 10 chữ số 0..9
                    let is_stroke = match class_id {
                        0 => {
                            (rr - 14).abs() <= 7
                                && (cc - 14).abs() <= 7
                                && ((rr - 14).abs() >= 5 || (cc - 14).abs() >= 5)
                        } // Khung vuông rỗng (số 0)
                        1 => (cc - 14).abs() <= 1 && (5..=22).contains(&rr), // Nét dọc giữa (số 1)
                        2 => (rr - 8).abs() <= 1 || (rr - 20).abs() <= 1, // 2 nét ngang trên/dưới
                        3 => (rr - 14).abs() <= 1 && (5..=22).contains(&cc), // Nét ngang giữa
                        4 => (rr - cc).abs() <= 1 && (5..=22).contains(&rr), // Đường chéo chính '\'
                        5 => (rr + cc - 27).abs() <= 1 && (5..=22).contains(&rr), // Đường chéo phụ '/'
                        6 => {
                            ((rr - 14).abs() <= 1 || (cc - 14).abs() <= 1)
                                && (6..=21).contains(&rr)
                                && (6..=21).contains(&cc)
                        } // Dấu cộng '+'
                        7 => (rr - 14).pow(2) + (cc - 14).pow(2) <= 25, // Hình tròn đặc ở tâm
                        8 => {
                            (rr - 7).abs() <= 2 && (cc - 7).abs() <= 2
                                || (rr - 20).abs() <= 2 && (cc - 20).abs() <= 2
                        } // 2 chấm góc chéo
                        _ => {
                            (rr - 7).abs() <= 2 && (cc - 20).abs() <= 2
                                || (rr - 20).abs() <= 2 && (cc - 7).abs() <= 2
                        } // 2 chấm góc chéo ngược
                    };

                    // Trộn thêm nhiễu nền để bài toán thực tế hơn
                    let noise = next_f32() * 0.25;
                    let pixel = if is_stroke {
                        (0.85 + noise).min(1.0)
                    } else {
                        noise
                    };
                    images.push(pixel);
                }
            }
        }

        Self {
            images,
            labels,
            n_samples,
        }
    }

    // Cắt 1 Mini-Batch từ vị trí `start` với kích thước `batch_size` và chuyển thành Tensor trên `device`
    fn get_batch<B: Backend>(
        &self,
        start: usize,
        batch_size: usize,
        device: &B::Device,
    ) -> (Tensor<B, 4>, Tensor<B, 1, Int>) {
        let end = (start + batch_size).min(self.n_samples);
        let actual_bs = end - start;

        let img_slice = self.images[start * 784..end * 784].to_vec();
        let lbl_slice = self.labels[start..end].to_vec();

        // Đóng gói mảng phẳng -> Tensor 4D [actual_bs, 1, 28, 28]
        let x =
            Tensor::<B, 4>::from_data(TensorData::new(img_slice, [actual_bs, 1, 28, 28]), device);
        // Đóng gói nhãn -> Tensor 1D kiểu Int [actual_bs]
        let y = Tensor::<B, 1, Int>::from_data(TensorData::new(lbl_slice, [actual_bs]), device);
        (x, y)
    }
}

// =========================================================================
// PHẦN 4: [M] HÀM ĐÁNH GIÁ ĐỘ CHÍNH XÁC (ACCURACY) TRÊN TẬP TEST
// =========================================================================
fn evaluate_accuracy<B: Backend>(
    model: &MnistCnn<B>,
    dataset: &SyntheticMnist,
    batch_size: usize,
    device: &B::Device,
) -> f64 {
    let mut correct = 0usize;

    for start in (0..dataset.n_samples).step_by(batch_size) {
        let (x, y) = dataset.get_batch::<B>(start, batch_size, device);
        let logits = model.forward(x);

        // Lấy chỉ số lớp dự đoán cao nhất ở chiều 1 -> ép về Vec<i64> để so khớp
        // (Dùng `.convert::<i64>()` để chạy giống hệt nhau trên cả NdArray i64 lẫn Wgpu i32!)
        let preds = logits
            .argmax(1)
            .into_data()
            .convert::<i64>()
            .to_vec::<i64>()
            .expect("Chuyen preds sang Vec<i64>");
        let targets = y
            .into_data()
            .convert::<i64>()
            .to_vec::<i64>()
            .expect("Chuyen targets sang Vec<i64>");

        for (p, t) in preds.iter().zip(targets.iter()) {
            if p == t {
                correct += 1;
            }
        }
    }

    (correct as f64) / (dataset.n_samples as f64) * 100.0
}

// =========================================================================
// PHẦN 5: VÒNG LẶP HUẤN LUYỆN MINI-BATCH VỚI ADAM OPTIMIZER
// =========================================================================
fn main() {
    let device = Default::default();
    let backend_name = if cfg!(feature = "gpu") {
        "Autodiff<Wgpu> (GPU)"
    } else {
        "Autodiff<NdArray> (CPU)"
    };

    // 1. Sinh 1.000 ảnh Train và 200 ảnh Test (hạt giống khác nhau để tách biệt hoàn toàn)
    let train_data = SyntheticMnist::generate(1000, 42);
    let test_data = SyntheticMnist::generate(200, 999);

    // 2. Khởi tạo mô hình CNN, hàm mất mát CrossEntropy và bộ tối ưu Adam
    let mut model = MnistCnn::<MyBackend>::new(&device);
    let loss_fn = CrossEntropyLossConfig::new().init(&device);
    let mut optim = AdamConfig::new().init();

    let epochs = 8;
    let batch_size = 32;
    let learning_rate = 3e-3;

    println!("================ BURN-MNIST-CNN (STEP 2: FULL TRAINING) ================");
    println!("Backend : {backend_name}");
    println!(
        "Dataset : Train={} anh | Test={} anh | Batch={} | LR={}",
        train_data.n_samples, test_data.n_samples, batch_size, learning_rate
    );
    println!("------------------------------------------------------------------------");

    let total_t0 = Instant::now();

    for epoch in 1..=epochs {
        let ep_t0 = Instant::now();
        let mut epoch_loss = 0.0f64;
        let mut n_batches = 0usize;

        // Duyệt qua toàn bộ tập Train theo từng Mini-Batch 32 ảnh
        for start in (0..train_data.n_samples).step_by(batch_size) {
            let (images, targets) = train_data.get_batch::<MyBackend>(start, batch_size, &device);

            // BƯỚC 1: Lượt đi (Forward Pass)
            let logits = model.forward(images);

            // BƯỚC 2: Tính sai số (Cross-Entropy Loss)
            let loss = loss_fn.forward(logits, targets);
            epoch_loss += loss.clone().into_scalar() as f64;
            n_batches += 1;

            // BƯỚC 3: Lan truyền ngược (Backward Pass) -> tính đạo hàm cho mọi lớp Conv2d/Linear
            let grads = loss.backward();
            let grads = GradientsParams::from_grads(grads, &model);

            // BƯỚC 4: Cập nhật trọng số bằng Adam (Burn tiêu thụ model cũ và trả về model mới)
            model = optim.step(learning_rate, model, grads);
        }

        let avg_loss = epoch_loss / (n_batches as f64);
        let test_acc = evaluate_accuracy(&model, &test_data, batch_size, &device);
        let ep_ms = ep_t0.elapsed().as_secs_f64() * 1000.0;

        println!(
            "  Epoch {:>2}/{epochs} | Train Loss: {:.4} | Test Acc: {:>6.2}% | Time: {:>7.1} ms",
            epoch, avg_loss, test_acc, ep_ms
        );
    }

    println!("------------------------------------------------------------------------");
    println!(
        "Hoan tat huan luyen trong {:.2} giay!",
        total_t0.elapsed().as_secs_f64()
    );
    println!("========================================================================");
}

// 3. Chạy và kiểm chứng trên PowerShell
// # 1. Chạy huấn luyện trên CPU (NdArray)
// cargo run --release

// # 2. (Tùy chọn) Thử chuyển sang chạy trên GPU (WGPU - DX12/Vulkan) mà KHÔNG ĐỔI CODE MÔ HÌNH!
// cargo run --release --no-default-features --features gpu

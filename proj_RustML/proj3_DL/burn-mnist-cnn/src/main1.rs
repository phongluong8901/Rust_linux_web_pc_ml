use burn::backend::{Autodiff, NdArray};
use burn::module::Module;
use burn::nn::conv::{Conv2d, Conv2dConfig};
use burn::nn::loss::CrossEntropyLossConfig;
use burn::nn::pool::{MaxPool2d, MaxPool2dConfig};
use burn::nn::{Linear, LinearConfig, PaddingConfig2d, Relu};
use burn::tensor::backend::Backend;
use burn::tensor::{Int, Tensor};

// =========================================================================
// PHẦN 1: ĐỊNH NGHĨA KIẾN TRÚC MẠNG CNN ĐỘC LẬP PHẦN CỨNG (`B: Backend`)
// Luồng biến đổi kích thước Tensor (Shape) cho ảnh MNIST (1 kênh xám, 28x28):
//   Input   : [Batch,  1, 28, 28]
//   Conv1   : [Batch,  8, 28, 28]  (kernel 3x3, padding Same -> giữ nguyên 28x28)
//   ReLU    : [Batch,  8, 28, 28]
//   Pool1   : [Batch,  8, 14, 14]  (MaxPool 2x2, stride 2 -> giảm một nửa)
//   Conv2   : [Batch, 16, 14, 14]  (kernel 3x3, padding Same -> giữ nguyên 14x14)
//   ReLU    : [Batch, 16, 14, 14]
//   Pool2   : [Batch, 16,  7,  7]  (MaxPool 2x2, stride 2 -> còn 7x7)
//   Flatten : [Batch, 16 * 7 * 7] = [Batch, 784]
//   Linear1 : [Batch, 64] -> ReLU
//   Linear2 : [Batch, 10]          (10 điểm số logits tương ứng chữ số 0..9)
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
    // Khởi tạo toàn bộ các lớp mạng trên thiết bị đích `device` (CPU hoặc GPU)
    pub fn new(device: &B::Device) -> Self {
        // Lớp tích chập 1: nhận 1 kênh ảnh xám -> xuất 8 bản đồ đặc trưng (feature maps)
        let conv1 = Conv2dConfig::new([1, 8], [3, 3])
            .with_padding(PaddingConfig2d::Same)
            .init(device);

        // Lớp tích chập 2: nhận 8 kênh -> xuất 16 bản đồ đặc trưng
        let conv2 = Conv2dConfig::new([8, 16], [3, 3])
            .with_padding(PaddingConfig2d::Same)
            .init(device);

        // Lớp gộp cực đại 2x2, bước nhảy 2 (giảm kích thước ảnh đi 2 lần mỗi chiều)
        let pool = MaxPool2dConfig::new([2, 2]).with_strides([2, 2]).init();

        // Lớp kết nối đầy đủ (Fully Connected): 16 * 7 * 7 = 784 -> 64 -> 10 lớp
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

    // Lượt đi (Forward Pass): nhận Tensor 4 chiều [Batch, Channels, Height, Width]
    // và trả về Tensor 2 chiều [Batch, 10] (logits cho 10 chữ số)
    pub fn forward(&self, images: Tensor<B, 4>) -> Tensor<B, 2> {
        let [batch_size, _, _, _] = images.dims();

        // Khối tích chập 1: [B, 1, 28, 28] -> [B, 8, 14, 14]
        let x = self.conv1.forward(images);
        let x = self.activation.forward(x);
        let x = self.pool.forward(x);

        // Khối tích chập 2: [B, 8, 14, 14] -> [B, 16, 7, 7]
        let x = self.conv2.forward(x);
        let x = self.activation.forward(x);
        let x = self.pool.forward(x);

        // Duỗi phẳng (Flatten) từ 4D sang 2D: [B, 16, 7, 7] -> [B, 784]
        let x = x.reshape([batch_size, 16 * 7 * 7]);

        // Bộ phân loại MLP ở cuối mạng: [B, 784] -> [B, 64] -> [B, 10]
        let x = self.fc1.forward(x);
        let x = self.activation.forward(x);
        self.fc2.forward(x)
    }
}

// =========================================================================
// PHẦN 2: CHỌN BACKEND & KIỂM CHỨNG FORWARD + LOSS + BACKWARD
// Sau này muốn đổi sang GPU (Wgpu), chỉ cần đổi đúng 1 dòng `type MyBackend` này!
// =========================================================================
type MyBackend = Autodiff<NdArray<f32>>;

fn main() {
    let device = Default::default(); // Thiết bị mặc định của NdArray (CPU)

    // 1. Khởi tạo mô hình CNN trên `device`
    let model = MnistCnn::<MyBackend>::new(&device);

    // 2. Tạo 1 batch giả lập gồm 4 ảnh xám kích thước 28x28: shape [4, 1, 28, 28]
    //    (Dùng phân phối chuẩn mặc định để kiểm tra thông suốt đường đi của Tensor)
    let dummy_images = Tensor::<MyBackend, 4>::random(
        [4, 1, 28, 28],
        burn::tensor::Distribution::Normal(0.0, 1.0),
        &device,
    );

    // Nhãn thật (ground truth) cho 4 ảnh trong batch: ví dụ chữ số [3, 7, 1, 9]
    let dummy_targets = Tensor::<MyBackend, 1, Int>::from_ints([3, 7, 1, 9], &device);

    // 3. Chạy lượt đi (Forward Pass)
    let logits = model.forward(dummy_images);
    let preds = logits.clone().argmax(1); // Lấy chỉ số lớp có điểm cao nhất (0..9)

    // 4. Tính hàm mất mát phân loại đa lớp (Cross-Entropy Loss)
    let loss_fn = CrossEntropyLossConfig::new().init(&device);
    let loss = loss_fn.forward(logits.clone(), dummy_targets);
    let loss_val = loss.clone().into_scalar();

    // 5. Chạy lan truyền ngược (Backward Pass) qua `Autodiff`
    //    Nếu dòng này chạy mượt -> toàn bộ đồ thị đạo hàm của CNN đã hoạt động!
    let _grads = loss.backward();

    println!("================ BURN-MNIST-CNN (STEP 1) ================");
    println!("Backend        : Autodiff<NdArray<f32>> (CPU)");
    println!("Output logits  : shape {:?}", logits.dims());
    println!("Predicted class: {:?}", preds.into_data());
    println!(
        "Initial Loss   : {:.4} (ky vong ~ln(10) = 2.3026 khi chua train)",
        loss_val
    );
    println!("Backward Pass  : [OK] Da tinh xong gradient cho toan bo tham so CNN!");
    println!("=========================================================");
}

// 4. Chạy và kiểm chứng trên PowerShell
// # Lần đầu biên dịch Burn sẽ mất khoảng 1-2 phút, các lần sau rất nhanh
// cargo run --release

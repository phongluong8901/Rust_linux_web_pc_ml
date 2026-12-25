use burn::backend::{Autodiff, NdArray};
use burn::nn::conv::{Conv2d, Conv2dConfig, ConvTranspose2d, ConvTranspose2dConfig};
use burn::nn::pool::{MaxPool2d, MaxPool2dConfig};
use burn::nn::{PaddingConfig2d, Relu};
use burn::optim::{AdamConfig, GradientsParams, Optimizer};
use burn::prelude::*;
use burn::tensor::activation::sigmoid;
use burn::tensor::TensorData;

// ============================================================================
// DỰ ÁN 2.2: U-NET IMAGE SEGMENTATION (BURN)
//
// Tại sao bài toán phân đoạn ảnh (Segmentation) cần U-Net (Ronneberger, 2015)?
//   - Phân loại ảnh (ResNet) chỉ cần biết "ảnh có con mèo không" -> giảm kích thước
//     ảnh xuống 1 vector là xong.
//   - Phân đoạn ảnh cần dự đoán nhãn cho TỪNG PIXEL (vật thể vs nền) -> đầu ra
//     phải có cùng kích thước [H, W] với ảnh đầu vào.
//
// Kiến trúc hình chữ U:
//   1. Encoder (Contracting Path): Dùng Conv + MaxPool giảm dần H, W để hiểu
//      "ngữ cảnh" (cái gì đang xuất hiện).
//   2. Bottleneck: Đáy chữ U, chứa đặc trưng cô đọng nhất.
//   3. Decoder (Expanding Path): Dùng ConvTranspose2d phóng to lại H, W.
//   4. Skip Connections (Concat theo chiều Channel): Nối thẳng bản đồ đặc trưng
//      sắc nét từ Encoder sang Decoder cùng độ phân giải -> giữ lại biên cạnh
//      chi tiết của từng pixel!
// ============================================================================

/// Khối DoubleConv cơ bản của U-Net: Conv 3x3 -> ReLU -> Conv 3x3 -> ReLU
/// Dùng `PaddingConfig2d::Same` để giữ nguyên kích thước không gian [H, W].
#[derive(Module, Debug)]
struct DoubleConv<B: Backend> {
    conv1: Conv2d<B>,
    conv2: Conv2d<B>,
    relu: Relu,
}

impl<B: Backend> DoubleConv<B> {
    fn new(in_c: usize, out_c: usize, device: &B::Device) -> Self {
        let conv1 = Conv2dConfig::new([in_c, out_c], [3, 3])
            .with_padding(PaddingConfig2d::Same)
            .init(device);
        let conv2 = Conv2dConfig::new([out_c, out_c], [3, 3])
            .with_padding(PaddingConfig2d::Same)
            .init(device);
        Self {
            conv1,
            conv2,
            relu: Relu::new(),
        }
    }

    fn forward(&self, x: Tensor<B, 4>) -> Tensor<B, 4> {
        let x = self.relu.forward(self.conv1.forward(x));
        self.relu.forward(self.conv2.forward(x))
    }
}

/// Mạng Mini U-Net 2 tầng (Encoder 2 tầng -> Bottleneck -> Decoder 2 tầng)
/// Ảnh đầu vào: [N, 1, 16, 16] -> Mask đầu ra: [N, 1, 16, 16] (xác suất mỗi pixel thuộc vật thể)
#[derive(Module, Debug)]
struct MiniUNet<B: Backend> {
    // --- Encoder ---
    enc1: DoubleConv<B>, // 1 -> 8 kênh   (16x16)
    enc2: DoubleConv<B>, // 8 -> 16 kênh  (8x8)
    pool: MaxPool2d,     // Giảm H, W đi 2 lần

    // --- Bottleneck ---
    bottleneck: DoubleConv<B>, // 16 -> 32 kênh (4x4)

    // --- Decoder ---
    up2: ConvTranspose2d<B>, // Phóng 4x4 -> 8x8, giảm 32 -> 16 kênh
    dec2: DoubleConv<B>,     // Nhận 16 (từ up2) + 16 (skip enc2) = 32 -> 16 kênh
    up1: ConvTranspose2d<B>, // Phóng 8x8 -> 16x16, giảm 16 -> 8 kênh
    dec1: DoubleConv<B>,     // Nhận 8 (từ up1) + 8 (skip enc1) = 16 -> 8 kênh

    // Lớp Conv 1x1 cuối cùng chiếu 8 kênh về 1 kênh mask (foreground logit)
    out_conv: Conv2d<B>,
}

impl<B: Backend> MiniUNet<B> {
    fn new(device: &B::Device) -> Self {
        Self {
            enc1: DoubleConv::new(1, 8, device),
            enc2: DoubleConv::new(8, 16, device),
            pool: MaxPool2dConfig::new([2, 2]).with_strides([2, 2]).init(),

            bottleneck: DoubleConv::new(16, 32, device),

            up2: ConvTranspose2dConfig::new([32, 16], [2, 2])
                .with_stride([2, 2])
                .init(device),
            dec2: DoubleConv::new(32, 16, device),

            up1: ConvTranspose2dConfig::new([16, 8], [2, 2])
                .with_stride([2, 2])
                .init(device),
            dec1: DoubleConv::new(16, 8, device),

            out_conv: Conv2dConfig::new([8, 1], [1, 1]).init(device),
        }
    }

    fn forward(&self, x: Tensor<B, 4>) -> Tensor<B, 4> {
        // 1. Nhánh đi xuống (Encoder) - giữ lại s1, s2 làm Skip Connections
        let s1 = self.enc1.forward(x); // [N, 8, 16, 16]
        let p1 = self.pool.forward(s1.clone()); // [N, 8, 8, 8]

        let s2 = self.enc2.forward(p1); // [N, 16, 8, 8]
        let p2 = self.pool.forward(s2.clone()); // [N, 16, 4, 4]

        // 2. Đáy chữ U (Bottleneck)
        let b = self.bottleneck.forward(p2); // [N, 32, 4, 4]

        // 3. Nhánh đi lên (Decoder) + Nối Skip Connection theo chiều Channel (dim = 1)
        let u2 = self.up2.forward(b); // [N, 16, 8, 8]
        let d2 = self.dec2.forward(Tensor::cat(vec![u2, s2], 1)); // [N, 32, 8, 8] -> [N, 16, 8, 8]

        let u1 = self.up1.forward(d2); // [N, 8, 16, 16]
        let d1 = self.dec1.forward(Tensor::cat(vec![u1, s1], 1)); // [N, 16, 16, 16] -> [N, 8, 16, 16]

        // 4. Chiếu về 1 kênh logit và ép qua Sigmoid về xác suất [0, 1]
        sigmoid(self.out_conv.forward(d1))
    }
}

/// Hàm mất mát Soft Dice Loss (cực kỳ hiệu quả cho Segmentation khi vùng vật thể nhỏ):
///   Dice = (2 * |Pred ∩ Target| + eps) / (|Pred| + |Target| + eps)
///   Loss = 1 - Dice  (tiến về 0 khi dự đoán khớp hoàn hảo với mask thật)
fn dice_loss<B: Backend>(pred: Tensor<B, 4>, target: Tensor<B, 4>) -> Tensor<B, 1> {
    let eps = 1e-5;
    let intersection = (pred.clone() * target.clone()).sum();
    let union = pred.sum() + target.sum();
    let dice = (intersection * 2.0 + eps) / (union + eps);
    Tensor::ones_like(&dice) - dice
}

/// Tạo dữ liệu giả lập: 2 ảnh xám 16x16 có 1 hình vuông sáng (foreground) nằm trên nền nhiễu
fn make_synthetic_batch<B: Backend>(device: &B::Device) -> (Tensor<B, 4>, Tensor<B, 4>) {
    let (n, h, w) = (2, 16, 16);
    let mut img = vec![0.0f32; n * h * w];
    let mut mask = vec![0.0f32; n * h * w];

    // Ảnh 0: vật thể hình vuông ở góc trên-trái [3..9, 3..9]
    // Ảnh 1: vật thể hình vuông ở góc dưới-phải [7..13, 7..13]
    let boxes = [(3, 9, 3, 9), (7, 13, 7, 13)];

    for (b, &(r0, r1, c0, c1)) in boxes.iter().enumerate() {
        for r in 0..h {
            for c in 0..w {
                let idx = (b * h + r) * w + c;
                // Tạo chút nhiễu nền nhẹ để mạng phải học hình dạng chứ không chỉ ngưỡng đơn giản
                let noise = (((idx * 37 + 13) % 100) as f32 / 100.0) * 0.25;
                if r >= r0 && r < r1 && c >= c0 && c < c1 {
                    img[idx] = 0.85 + noise * 0.5;
                    mask[idx] = 1.0;
                } else {
                    img[idx] = noise;
                    mask[idx] = 0.0;
                }
            }
        }
    }

    let x = Tensor::from_data(TensorData::new(img, [n, 1, h, w]), device);
    let y = Tensor::from_data(TensorData::new(mask, [n, 1, h, w]), device);
    (x, y)
}

fn main() {
    // Khai báo Backend: NdArray (CPU) bọc trong Autodiff để tự động tính đạo hàm
    type MyBackend = Autodiff<NdArray<f32>>;
    let device = Default::default();

    let (x, y) = make_synthetic_batch::<MyBackend>(&device);
    let mut model = MiniUNet::<MyBackend>::new(&device);
    let mut optim = AdamConfig::new().init();

    println!("=== TRAIN MINI U-NET (DICE LOSS + ADAM) ===");
    for step in 1..=40 {
        let pred = model.forward(x.clone());
        let loss = dice_loss(pred.clone(), y.clone());

        // Lan truyền ngược và cập nhật trọng số theo phong cách Functional của Burn
        let grads = loss.backward();
        let grads = GradientsParams::from_grads(grads, &model);
        model = optim.step(0.02, model, grads);

        if step == 1 || step % 10 == 0 {
            let loss_val = loss.into_scalar();
            // Tính IoU gần đúng (ngưỡng 0.5)
            let pred_bin = pred.greater_elem(0.5).float();
            let inter = (pred_bin.clone() * y.clone()).sum().into_scalar();
            let union = (pred_bin + y.clone()).clamp(0.0, 1.0).sum().into_scalar();
            let iou = inter / (union + 1e-5);
            println!(
                "  Step {:2}: dice_loss = {:.5} | IoU = {:.4}",
                step, loss_val, iou
            );
        }
    }
}

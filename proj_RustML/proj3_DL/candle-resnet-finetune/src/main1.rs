use candle_core::{DType, Device, Result, Tensor};
use candle_nn::{conv2d, linear, Conv2d, Conv2dConfig, Linear, Module, VarBuilder, VarMap};

// =========================================================================
// PHẦN 1: KHỐI RESIDUAL BLOCK (TRÁI TIM CỦA KIẾN TRÚC RESNET)
// Công thức: y = ReLU( Conv2( ReLU( Conv1(x) ) ) + x )
// - `conv1` và `conv2` đều dùng kernel 3x3, padding = 1 -> giữ nguyên kích thước (H, W)
// - Nếu số kênh vào == số kênh ra -> cộng thẳng `x` (Skip Connection).
// =========================================================================
struct ResidualBlock {
    conv1: Conv2d,
    conv2: Conv2d,
}

impl ResidualBlock {
    // `vb` (VarBuilder) mang sẵn tiền tố tên (vd: "backbone.block1")
    // để tự động đặt tên trọng số là "backbone.block1.conv1.weight", ...
    fn new(channels: usize, vb: VarBuilder) -> Result<Self> {
        let cfg = Conv2dConfig {
            padding: 1, // Giữ nguyên chiều rộng & chiều cao ảnh sau khi tích chập 3x3
            ..Default::default()
        };
        let conv1 = conv2d(channels, channels, 3, cfg, vb.pp("conv1"))?;
        let conv2 = conv2d(channels, channels, 3, cfg, vb.pp("conv2"))?;
        Ok(Self { conv1, conv2 })
    }

    fn forward(&self, x: &Tensor) -> Result<Tensor> {
        // Nhánh chính F(x): Conv1 -> ReLU -> Conv2
        let h = self.conv1.forward(x)?.relu()?;
        let h = self.conv2.forward(&h)?;

        // Đường tắt Skip Connection: cộng thẳng đầu vào gốc `x` vào `h`, rồi đi qua ReLU
        (h + x)?.relu()
    }
}

// =========================================================================
// PHẦN 2: PHẦN XƯƠNG SỐNG TRÍCH XUẤT ĐẶC TRƯNG (RESNET BACKBONE)
// Tách riêng `ResNetBackbone` khỏi lớp phân loại cuối (`head`) là thiết kế chuẩn
// để ở Bước 2 ta có thể:
//   - Nạp trọng số pre-trained cho riêng `backbone` và ĐÓNG BĂNG nó.
//   - Thay thế `head` mới với số lớp tùy ý (vd: từ 10 lớp -> 3 lớp).
// =========================================================================
struct ResNetBackbone {
    stem: Conv2d, // Lớp mở đầu: biến ảnh 3 kênh RGB -> 16 kênh đặc trưng
    block1: ResidualBlock,
    block2: ResidualBlock,
}

impl ResNetBackbone {
    fn new(vb: VarBuilder) -> Result<Self> {
        // Stem: nhận ảnh màu 3 kênh [B, 3, 16, 16] -> xuất [B, 16, 16, 16]
        let stem_cfg = Conv2dConfig {
            padding: 1,
            ..Default::default()
        };
        let stem = conv2d(3, 16, 3, stem_cfg, vb.pp("stem"))?;
        let block1 = ResidualBlock::new(16, vb.pp("block1"))?;
        let block2 = ResidualBlock::new(16, vb.pp("block2"))?;

        Ok(Self {
            stem,
            block1,
            block2,
        })
    }

    // Trả về vector đặc trưng (embedding) kích thước [Batch, 16] cho mỗi ảnh
    fn forward(&self, x: &Tensor) -> Result<Tensor> {
        let x = self.stem.forward(x)?.relu()?;
        let x = self.block1.forward(&x)?;
        let x = self.block2.forward(&x)?;

        // Global Average Pooling (GAP):
        // x đang có shape [B, 16, H, W] -> lấy trung bình theo chiều H (dim 2) và W (dim 3)
        // Kết quả: [B, 16, 1, 1] -> flatten từ chiều 1 thành [B, 16]
        x.mean_keepdim(2)?.mean_keepdim(3)?.flatten_from(1)
    }
}

// =========================================================================
// PHẦN 3: MÔ HÌNH MINI-RESNET HOÀN CHỈNH (BACKBONE + CLASSIFIER HEAD)
// =========================================================================
struct MiniResNet {
    backbone: ResNetBackbone,
    head: Linear, // Lớp phân loại cuối: ánh xạ vector đặc trưng 16 chiều -> num_classes
}

impl MiniResNet {
    fn new(num_classes: usize, vb: VarBuilder) -> Result<Self> {
        let backbone = ResNetBackbone::new(vb.pp("backbone"))?;
        let head = linear(16, num_classes, vb.pp("head"))?;
        Ok(Self { backbone, head })
    }

    fn forward(&self, x: &Tensor) -> Result<Tensor> {
        let features = self.backbone.forward(x)?;
        self.head.forward(&features)
    }
}

fn main() -> Result<()> {
    let device = Device::Cpu;
    let weights_path = "resnet_pretrained.safetensors";

    println!("================ CANDLE-RESNET-FINETUNE (STEP 1) ================");

    // ---------------------------------------------------------------------
    // 1. KHỞI TẠO MÔ HÌNH A & LƯU TRỌNG SỐ RA FILE `.safetensors`
    // ---------------------------------------------------------------------
    let varmap_a = VarMap::new();
    // VarBuilder gắn với `varmap_a`: mọi lớp tạo ra sẽ tự động đăng ký trọng số vào `varmap_a`
    let vb_a = VarBuilder::from_varmap(&varmap_a, DType::F32, &device);
    let model_a = MiniResNet::new(5, vb_a)?; // Giả sử mô hình gốc phân loại 5 lớp

    // In danh sách tên các tensor trọng số đã được đăng ký trong VarMap
    let tensor_names: Vec<String> = varmap_a.data().lock().unwrap().keys().cloned().collect();
    println!("Tong so tensor trong so: {}", tensor_names.len());
    for name in &tensor_names {
        println!("  - {name}");
    }

    // Tạo 1 batch ảnh màu giả lập cố định: 2 ảnh, 3 kênh RGB, kích thước 16x16 -> [2, 3, 16, 16]
    let dummy_imgs = Tensor::randn(0.0f32, 1.0, (2, 3, 16, 16), &device)?;
    let out_a = model_a.forward(&dummy_imgs)?;

    // Lưu toàn bộ trọng số của `model_a` xuống ổ cứng theo chuẩn Safetensors (Hugging Face)
    varmap_a.save(weights_path)?;
    println!("\n[SAVED] Da xuat trong so ra tep: {weights_path}");

    // ---------------------------------------------------------------------
    // 2. KHỞI TẠO MÔ HÌNH B (TRỐNG) & NẠP LẠI TRỌNG SỐ TỪ `.safetensors`
    // ---------------------------------------------------------------------
    let mut varmap_b = VarMap::new();
    let vb_b = VarBuilder::from_varmap(&varmap_b, DType::F32, &device);
    let model_b = MiniResNet::new(5, vb_b)?;

    // Nạp trọng số từ file đĩa đè vào `varmap_b` (khớp tự động theo tên tensor!)
    varmap_b.load(weights_path)?;
    let out_b = model_b.forward(&dummy_imgs)?;

    // ---------------------------------------------------------------------
    // 3. KIỂM CHỨNG: ĐẦU RA CỦA MODEL A VÀ MODEL B PHẢI KHỚP NHAU 100% (DIFF = 0)
    // ---------------------------------------------------------------------
    let max_diff = (&out_a - &out_b)?
        .abs()?
        .flatten_all()?
        .max(0)?
        .to_scalar::<f32>()?;

    println!("Output shape     : {:?}", out_b.dims());
    println!("Max diff (A vs B): {:.6e} (ky vong 0.000000e0)", max_diff);
    println!("=================================================================");
    Ok(())
}

// 4. Chạy và kiểm chứng trên PowerShell
// cargo run --release

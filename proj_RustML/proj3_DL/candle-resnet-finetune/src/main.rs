// Sang Bước 2 (bước cuối của candle-resnet-finetune): thực hiện Fine-tuning (Transfer Learning) chuẩn thực tế với Candle:

// Đóng băng (Freeze) Backbone bằng VarBuilder::from_mmaped_safetensors:
// Điểm cực hay của Candle là tách biệt rõ giữa Tensor thường (chỉ đọc, không cập nhật) và Var (biến học được nằm trong VarMap).
// Khi nạp phần backbone từ file resnet_pretrained.safetensors bằng from_mmaped_safetensors, toàn bộ trọng số của Backbone được ánh xạ trực tiếp từ ổ cứng (memory-mapped) dưới dạng Tensor tĩnh $\rightarrow$ tự động đóng băng 100% mà không cần viết thêm dòng code nào.
// Gắn Classifier Head mới (3 lớp tùy chỉnh) vào VarMap riêng:
// Khởi tạo một head_varmap mới chỉ chứa trọng số của lớp Linear(16 -> 3).
// Truyền head_varmap.all_vars() vào bộ tối ưu AdamW $\rightarrow$ chỉ duy nhất lớp head được cập nhật trọng số, tốc độ huấn luyện cực nhanh và không làm hỏng đặc trưng đã học của Backbone.
// Huấn luyện & Đánh giá trên tập ảnh màu RGB (16 × 16 × 3, 3 lớp):
// Sinh 180 ảnh Train và 60 ảnh Test thuộc 3 lớp màu/họa tiết khác nhau (Lớp 0: thiên Đỏ, Lớp 1: thiên Xanh lá, Lớp 2: thiên Xanh dương kèm nhiễu ngẫu nhiên), theo dõi Loss giảm và Test Accuracy tăng vọt sau 25 epoch.

use candle_core::{DType, Device, Result, Tensor};
use candle_nn::{
    conv2d, linear, loss, AdamW, Conv2d, Conv2dConfig, Linear, Module, Optimizer, ParamsAdamW,
    VarBuilder, VarMap,
};
use std::path::Path;
use std::time::Instant;

// =========================================================================
// PHẦN 1: KIẾN TRÚC RESNET BACKBONE (GIỮ NGUYÊN TỪ BƯỚC 1)
// =========================================================================
struct ResidualBlock {
    conv1: Conv2d,
    conv2: Conv2d,
}

impl ResidualBlock {
    fn new(channels: usize, vb: VarBuilder) -> Result<Self> {
        let cfg = Conv2dConfig {
            padding: 1,
            ..Default::default()
        };
        let conv1 = conv2d(channels, channels, 3, cfg, vb.pp("conv1"))?;
        let conv2 = conv2d(channels, channels, 3, cfg, vb.pp("conv2"))?;
        Ok(Self { conv1, conv2 })
    }

    fn forward(&self, x: &Tensor) -> Result<Tensor> {
        let h = self.conv1.forward(x)?.relu()?;
        let h = self.conv2.forward(&h)?;
        (h + x)?.relu() // Skip Connection
    }
}

struct ResNetBackbone {
    stem: Conv2d,
    block1: ResidualBlock,
    block2: ResidualBlock,
}

impl ResNetBackbone {
    fn new(vb: VarBuilder) -> Result<Self> {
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

    // Trích xuất vector đặc trưng [Batch, 16] từ ảnh RGB [Batch, 3, 16, 16]
    fn forward(&self, x: &Tensor) -> Result<Tensor> {
        let x = self.stem.forward(x)?.relu()?;
        let x = self.block1.forward(&x)?;
        let x = self.block2.forward(&x)?;
        // Global Average Pooling: [B, 16, 16, 16] -> [B, 16]
        x.mean_keepdim(2)?.mean_keepdim(3)?.flatten_from(1)
    }
}

// =========================================================================
// PHẦN 2: [M] MÔ HÌNH FINE-TUNE (BACKBONE ĐÓNG BĂNG + HEAD MỚI 3 LỚP)
// =========================================================================
struct FinetuneResNet {
    backbone: ResNetBackbone, // Nạp từ file .safetensors (frozen, không học lại)
    head: Linear,             // Khởi tạo mới trong VarMap riêng (chỉ học lớp này!)
}

impl FinetuneResNet {
    fn new(num_classes: usize, backbone_vb: VarBuilder, head_vb: VarBuilder) -> Result<Self> {
        // Nạp trọng số phần "backbone.*" từ file safetensors đã lưu ở Bước 1
        let backbone = ResNetBackbone::new(backbone_vb.pp("backbone"))?;
        // Tạo lớp phân loại mới "head.*" cho bài toán 3 lớp tùy chỉnh
        let head = linear(16, num_classes, head_vb.pp("head"))?;
        Ok(Self { backbone, head })
    }

    fn forward(&self, x: &Tensor) -> Result<Tensor> {
        let features = self.backbone.forward(x)?;
        self.head.forward(&features)
    }
}

// =========================================================================
// PHẦN 3: [M] SINH TẬP ẢNH MÀU RGB (16x16x3) CHO 3 LỚP TÙY CHỈNH
// - Lớp 0: Ảnh thiên kênh Đỏ (R cao)
// - Lớp 1: Ảnh thiên kênh Xanh lá (G cao)
// - Lớp 2: Ảnh thiên kênh Xanh dương (B cao)
// Cộng thêm nhiễu ngẫu nhiên để mô hình phải học phân tách tổng quát.
// =========================================================================
fn generate_rgb_dataset(n_samples: usize, seed: u64, device: &Device) -> Result<(Tensor, Tensor)> {
    let mut img_data = Vec::with_capacity(n_samples * 3 * 16 * 16);
    let mut labels = Vec::with_capacity(n_samples);
    let mut state = seed;

    let mut next_f32 = || -> f32 {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state as f32) / (u64::MAX as f32)
    };

    for i in 0..n_samples {
        let class_id = (i % 3) as u32;
        labels.push(class_id);

        // Thứ tự chiều chuẩn của Candle/PyTorch là NCHW: [Channel 0 (R), Channel 1 (G), Channel 2 (B)]
        for c in 0..3u32 {
            let base = if c == class_id { 0.75 } else { 0.25 };
            for _ in 0..(16 * 16) {
                let noise = (next_f32() - 0.5) * 0.4;
                img_data.push((base + noise).clamp(0.0, 1.0));
            }
        }
    }

    let images = Tensor::from_vec(img_data, (n_samples, 3, 16, 16), device)?;
    let targets = Tensor::from_vec(labels, (n_samples,), device)?;
    Ok((images, targets))
}

// Tính Accuracy (%) trên toàn bộ batch: so sánh argmax(logits) với nhãn thật `targets`
fn compute_accuracy(logits: &Tensor, targets: &Tensor) -> Result<f32> {
    let preds = logits.argmax(1)?;
    let correct = preds.eq(targets)?.to_dtype(DType::F32)?;
    let acc = correct.mean_all()?.to_scalar::<f32>()?;
    Ok(acc * 100.0)
}

fn main() -> Result<()> {
    let device = Device::Cpu;
    let pretrained_path = "resnet_pretrained.safetensors";
    let finetuned_head_path = "resnet_finetuned_head.safetensors";

    // Nếu chưa có file trọng số từ Bước 1 thì tự động tạo sẵn 1 file pre-trained mẫu
    if !Path::new(pretrained_path).exists() {
        let tmp_map = VarMap::new();
        let tmp_vb = VarBuilder::from_varmap(&tmp_map, DType::F32, &device);
        let _ = ResNetBackbone::new(tmp_vb.pp("backbone"))?;
        tmp_map.save(pretrained_path)?;
        println!("[INFO] Chua thay {pretrained_path}, da tu dong tao trong so pre-trained mau.");
    }

    println!("================ CANDLE-RESNET-FINETUNE (STEP 2) ================");

    // 1. NẠP BACKBONE TỪ FILE `.safetensors` (MEMORY-MAPPED -> TỰ ĐỘNG ĐÓNG BĂNG!)
    //    `unsafe` là do cơ chế mmap yêu cầu file không bị tiến trình khác sửa đổi khi đang đọc.
    let backbone_vb =
        unsafe { VarBuilder::from_mmaped_safetensors(&[pretrained_path], DType::F32, &device)? };

    // 2. TẠO `VarMap` RIÊNG CHỈ CHO LỚP CLASSIFIER HEAD MỚI (3 LỚP)
    let head_varmap = VarMap::new();
    let head_vb = VarBuilder::from_varmap(&head_varmap, DType::F32, &device);

    let model = FinetuneResNet::new(3, backbone_vb, head_vb)?;

    println!("Backbone      : Da nap & DONG BANG (frozen) tu '{pretrained_path}'");
    println!(
        "Trainable Vars: {} tensor (chi duy nhat lop 'head.weight' va 'head.bias')",
        head_varmap.all_vars().len()
    );

    // 3. SINH DỮ LIỆU TRAIN (180 ảnh) VÀ TEST (60 ảnh)
    let (train_x, train_y) = generate_rgb_dataset(180, 42, &device)?;
    let (test_x, test_y) = generate_rgb_dataset(60, 999, &device)?;

    // Đánh giá Accuracy trước khi Fine-tune (lớp head mới khởi tạo ngẫu nhiên -> ~33%)
    let init_acc = compute_accuracy(&model.forward(&test_x)?, &test_y)?;
    println!("Test Accuracy truoc khi Fine-tune: {:.2}%", init_acc);
    println!("-----------------------------------------------------------------");

    // 4. KHỞI TẠO BỘ TỐI ƯU ADAMW CHỈ CẬP NHẬT CÁC BIẾN TRONG `head_varmap`
    let mut optimizer = AdamW::new(
        head_varmap.all_vars(),
        ParamsAdamW {
            lr: 0.05,
            weight_decay: 0.01,
            ..Default::default()
        },
    )?;

    let epochs = 25;
    let t0 = Instant::now();

    for epoch in 1..=epochs {
        // Lượt đi -> Cross-Entropy Loss -> Lan truyền ngược & Cập nhật `head`
        let logits = model.forward(&train_x)?;
        let loss = loss::cross_entropy(&logits, &train_y)?;
        optimizer.backward_step(&loss)?;

        if epoch == 1 || epoch % 5 == 0 || epoch == epochs {
            let loss_val = loss.to_scalar::<f32>()?;
            let test_acc = compute_accuracy(&model.forward(&test_x)?, &test_y)?;
            println!(
                "  Epoch {:>2}/{epochs} | Train Loss: {:.4} | Test Acc: {:>6.2}%",
                epoch, loss_val, test_acc
            );
        }
    }

    // 5. LƯU RIÊNG TRỌNG SỐ LỚP HEAD ĐÃ FINE-TUNE (CHỈ NẶNG VÀI TRĂM BYTE!)
    head_varmap.save(finetuned_head_path)?;

    println!("-----------------------------------------------------------------");
    println!(
        "Hoan tat Fine-tuning trong {:.2} ms!",
        t0.elapsed().as_secs_f64() * 1000.0
    );
    println!("[SAVED] Da xuat trong so Head da tinh chinh -> '{finetuned_head_path}'");
    println!("=================================================================");
    Ok(())
}

// 3. Chạy và kiểm chứng trên PowerShell
// cargo run --release

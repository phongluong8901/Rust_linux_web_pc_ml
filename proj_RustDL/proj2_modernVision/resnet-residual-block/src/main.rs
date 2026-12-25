use candle_core::{DType, Device, Module, ModuleT, Result, Tensor};
use candle_nn::{
    batch_norm, conv2d_no_bias, linear, loss, BatchNorm, BatchNormConfig, Conv2d, Conv2dConfig,
    Linear, Optimizer, VarBuilder, VarMap, SGD,
};

// ============================================================================
// DỰ ÁN 2.1: RESNET RESIDUAL BLOCK (CANDLE)
//
// Tại sao mạng CNN càng sâu lại càng khó học (Vanishing Gradient)?
//   - Trong mạng thường (Plain CNN): y = F(x). Khi backward qua hàng chục lớp
//     Conv + ReLU, đạo hàm bị nhân liên tiếp với các số nhỏ -> tụt dần về 0.
//
// Giải pháp của ResNet (He et al., 2015):
//   - Học phần dư (Residual): y = ReLU(F(x) + shortcut(x))
//   - Khi backward: d(F(x) + x)/dx = dF/dx + 1.
//     Số "+ 1" tạo thành "đường cao tốc" (gradient highway) cho phép gradient
//     chảy thẳng từ lớp cuối về lớp đầu mà không bị tiêu biến!
// ============================================================================

/// Khối Residual cơ bản (BasicBlock trong ResNet-18 / ResNet-34):
///   x -> Conv3x3 -> BN -> ReLU -> Conv3x3 -> BN -> (+ shortcut(x)) -> ReLU
struct ResidualBlock {
    conv1: Conv2d,
    bn1: BatchNorm,
    conv2: Conv2d,
    bn2: BatchNorm,
    // Nếu đổi số kênh (in_c != out_c) hoặc giảm kích thước ảnh (stride > 1),
    // ta cần 1 lớp Conv 1x1 + BN trên nhánh tắt để khớp shape trước khi cộng.
    downsample: Option<(Conv2d, BatchNorm)>,
    use_skip: bool, // Cờ bật/tắt Skip Connection để so sánh Plain CNN vs ResNet
}

impl ResidualBlock {
    fn new(
        in_c: usize,
        out_c: usize,
        stride: usize,
        use_skip: bool,
        vb: VarBuilder,
    ) -> Result<Self> {
        // Dùng conv2d_no_bias vì lớp BatchNorm ngay sau đó đã có tham số beta (bias)
        let cfg1 = Conv2dConfig {
            padding: 1,
            stride,
            ..Default::default()
        };
        let cfg2 = Conv2dConfig {
            padding: 1,
            stride: 1,
            ..Default::default()
        };

        let conv1 = conv2d_no_bias(in_c, out_c, 3, cfg1, vb.pp("conv1"))?;
        let bn1 = batch_norm(out_c, BatchNormConfig::default(), vb.pp("bn1"))?;
        let conv2 = conv2d_no_bias(out_c, out_c, 3, cfg2, vb.pp("conv2"))?;
        let bn2 = batch_norm(out_c, BatchNormConfig::default(), vb.pp("bn2"))?;

        // Chỉ tạo nhánh chiếu (projection shortcut) khi shape đầu vào != shape đầu ra
        let downsample = if stride != 1 || in_c != out_c {
            let ds_cfg = Conv2dConfig {
                stride,
                ..Default::default()
            };
            let ds_conv = conv2d_no_bias(in_c, out_c, 1, ds_cfg, vb.pp("ds_conv"))?;
            let ds_bn = batch_norm(out_c, BatchNormConfig::default(), vb.pp("ds_bn"))?;
            Some((ds_conv, ds_bn))
        } else {
            None
        };

        Ok(Self {
            conv1,
            bn1,
            conv2,
            bn2,
            downsample,
            use_skip,
        })
    }

    fn forward(&self, x: &Tensor, train: bool) -> Result<Tensor> {
        // Nhánh chính F(x)
        let mut out = self.conv1.forward(x)?;
        out = self.bn1.forward_t(&out, train)?;
        out = out.relu()?;
        out = self.conv2.forward(&out)?;
        out = self.bn2.forward_t(&out, train)?;

        // Cộng nhánh tắt (Skip Connection) nếu được bật
        if self.use_skip {
            let shortcut = match &self.downsample {
                Some((ds_conv, ds_bn)) => ds_bn.forward_t(&ds_conv.forward(x)?, train)?,
                None => x.clone(),
            };
            out = (out + shortcut)?;
        }

        out.relu()
    }
}

/// Mạng Mini-ResNet hoàn chỉnh:
///   Stem (Conv 3x3 + BN + ReLU) -> N ResidualBlocks -> Global Avg Pool -> Linear
struct MiniResNet {
    stem_conv: Conv2d,
    stem_bn: BatchNorm,
    blocks: Vec<ResidualBlock>,
    fc: Linear,
}

impl MiniResNet {
    fn new(num_classes: usize, num_blocks: usize, use_skip: bool, vb: VarBuilder) -> Result<Self> {
        let stem_cfg = Conv2dConfig {
            padding: 1,
            stride: 1,
            ..Default::default()
        };
        // Ảnh đầu vào 3 kênh (RGB) -> chiếu lên 16 kênh đặc trưng
        let stem_conv = conv2d_no_bias(3, 16, 3, stem_cfg, vb.pp("stem_conv"))?;
        let stem_bn = batch_norm(16, BatchNormConfig::default(), vb.pp("stem_bn"))?;

        let mut blocks = Vec::with_capacity(num_blocks);
        // Nửa đầu giữ 16 kênh, nửa sau tăng lên 32 kênh kèm giảm kích thước ảnh 2x (stride = 2)
        let mid = num_blocks / 2;
        for i in 0..num_blocks {
            let (in_c, out_c, stride) = if i < mid {
                (16, 16, 1)
            } else if i == mid {
                (16, 32, 2) // Downsample H, W đi một nửa, nhân đôi số kênh
            } else {
                (32, 32, 1)
            };
            blocks.push(ResidualBlock::new(
                in_c,
                out_c,
                stride,
                use_skip,
                vb.pp(format!("block_{i}")),
            )?);
        }

        let fc = linear(32, num_classes, vb.pp("fc"))?;
        Ok(Self {
            stem_conv,
            stem_bn,
            blocks,
            fc,
        })
    }

    fn forward(&self, x: &Tensor, train: bool) -> Result<Tensor> {
        let mut h = self.stem_conv.forward(x)?;
        h = self.stem_bn.forward_t(&h, train)?;
        h = h.relu()?;

        for block in &self.blocks {
            h = block.forward(&h, train)?;
        }

        // Global Average Pooling (GAP):
        //   Gộp toàn bộ chiều không gian (H, W) thành trung bình cộng -> [N, C, H, W] thành [N, C]
        //   Giúp giảm mạnh số tham số ở lớp Linear cuối và bất biến với kích thước ảnh.
        let gap = h.mean((2, 3))?;
        self.fc.forward(&gap)
    }
}

/// Tính L2 norm (độ lớn) của gradient tại lớp đầu tiên (`stem_conv`)
fn measure_first_layer_grad_norm(use_skip: bool, x: &Tensor, y: &Tensor) -> Result<f32> {
    let varmap = VarMap::new();
    let vb = VarBuilder::from_varmap(&varmap, DType::F32, x.device());
    let model = MiniResNet::new(4, 10, use_skip, vb)?;

    let logits = model.forward(x, true)?;
    let loss = loss::cross_entropy(&logits, y)?;
    let grads = loss.backward()?;

    // Lấy gradient của trọng số lớp đầu tiên `stem_conv.weight`
    let data = varmap.data().lock().unwrap();
    let stem_w = data
        .get("stem_conv.weight")
        .expect("stem_conv.weight not found");
    let grad = grads.get(stem_w).expect("no grad for stem_conv");

    let norm = grad.sqr()?.sum_all()?.sqrt()?.to_scalar::<f32>()?;
    Ok(norm)
}

fn main() -> Result<()> {
    let device = Device::Cpu;
    // Tạo batch giả lập: 4 ảnh RGB kích thước 16x16 và nhãn thuộc 4 lớp (0..3)
    let x = Tensor::randn(0f32, 1.0, (4, 3, 16, 16), &device)?;
    let y = Tensor::new(&[0u32, 1, 2, 3], &device)?;

    // ========================================================================
    // THÍ NGHIỆM 1: So sánh độ lớn Gradient ở lớp đầu tiên (10 blocks sâu)
    // ========================================================================
    println!("=== 1. KIEM CHUNG VANISHING GRADIENT (10 BLOCKS = 21 LOP CONV) ===");
    let plain_norm = measure_first_layer_grad_norm(false, &x, &y)?;
    let resnet_norm = measure_first_layer_grad_norm(true, &x, &y)?;

    println!(
        "  Plain CNN (khong Skip) | stem_conv grad norm = {:.8}",
        plain_norm
    );
    println!(
        "  ResNet    (co Skip)    | stem_conv grad norm = {:.8}",
        resnet_norm
    );
    println!(
        "  -> Gradient o lop dau cua ResNet manh gap {:.1}x lan Plain CNN!\n",
        resnet_norm / plain_norm.max(1e-12)
    );

    // ========================================================================
    // THÍ NGHIỆM 2: Train thử Mini-ResNet trên batch giả lập
    // ========================================================================
    println!("=== 2. TRAIN MINI-RESNET (SGD + CROSS ENTROPY) ===");
    let varmap = VarMap::new();
    let vb = VarBuilder::from_varmap(&varmap, DType::F32, &device);
    let model = MiniResNet::new(4, 4, true, vb)?;
    let mut opt = SGD::new(varmap.all_vars(), 0.1)?;

    for step in 1..=15 {
        let logits = model.forward(&x, true)?;
        let loss = loss::cross_entropy(&logits, &y)?;
        opt.backward_step(&loss)?;

        if step == 1 || step % 5 == 0 {
            println!("  Step {:2}: loss = {:.6}", step, loss.to_scalar::<f32>()?);
        }
    }

    Ok(())
}

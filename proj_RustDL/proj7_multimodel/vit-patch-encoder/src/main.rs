use candle_core::{DType, Device, Module, Result, Tensor, D};
use candle_nn::{
    conv2d, layer_norm, linear, loss, ops::softmax, AdamW, Conv2d, Conv2dConfig, Init, LayerNorm,
    Linear, Optimizer, ParamsAdamW, VarBuilder, VarMap,
};

// ============================================================================
// DỰ ÁN 7.1: VISION TRANSFORMER (ViT) PATCH ENCODER (CANDLE)
//
// Nguyên lý của ViT (An Image is Worth 16x16 Words):
//   - Transformer vốn chỉ xử lý chuỗi 1D (token). Để đưa ảnh 2D [B, C, H, W] vào:
//     1. Cắt ảnh thành các ô vuông (patch) kích thước P x P (ở đây P = 16).
//        Ví dụ ảnh 64x64 -> (64/16) * (64/16) = 16 patch.
//     2. Chiếu tuyến tính từng patch (P*P*C chiều) về vector `d_model`.
//        Mẹo tối ưu: Conv2d(in=C, out=d_model, kernel=P, stride=P) tương đương
//        toán học 100% với bước cắt patch + chiếu Linear!
//     3. Ghép thêm [CLS] token (learnable) vào vị trí 0 -> chuỗi dài (N + 1).
//     4. Cộng Positional Embedding học được cỡ [1, N + 1, d_model].
//     5. Cho đi qua các lớp Transformer Encoder (Self-Attention 2 chiều, KHÔNG
//        dùng Causal Mask vì mọi vùng ảnh đều có thể nhìn nhau).
//     6. Lấy đầu ra tại vị trí [CLS] (index 0) để đưa vào Classifier Head.
// ============================================================================

/// Bước cắt ảnh thành patch 16x16 và chiếu tuyến tính sang d_model
struct PatchEmbed {
    proj: Conv2d,
    num_patches: usize,
}

impl PatchEmbed {
    fn new(
        img_size: usize,
        patch_size: usize,
        in_chans: usize,
        d_model: usize,
        vb: VarBuilder,
    ) -> Result<Self> {
        assert_eq!(
            img_size % patch_size,
            0,
            "img_size phai chia het cho patch_size"
        );
        let grid = img_size / patch_size;
        let num_patches = grid * grid;

        let cfg = Conv2dConfig {
            stride: patch_size,
            ..Default::default()
        };
        let proj = conv2d(in_chans, d_model, patch_size, cfg, vb.pp("proj"))?;
        Ok(Self { proj, num_patches })
    }

    /// [B, C, H, W] -> [B, num_patches, d_model]
    fn forward(&self, x: &Tensor) -> Result<Tensor> {
        // Conv2d cho ra [B, d_model, H/P, W/P]
        // flatten_from(2) -> [B, d_model, num_patches]
        // transpose(1, 2) -> [B, num_patches, d_model]
        self.proj
            .forward(x)?
            .flatten_from(2)?
            .transpose(1, 2)?
            .contiguous()
    }
}

/// Khối Transformer Encoder 2 chiều (Pre-LayerNorm + MHA + MLP GELU)
struct VitEncoderBlock {
    ln1: LayerNorm,
    qkv: Linear,
    out_proj: Linear,
    ln2: LayerNorm,
    fc1: Linear,
    fc2: Linear,
    n_heads: usize,
    head_dim: usize,
}

impl VitEncoderBlock {
    fn new(d_model: usize, n_heads: usize, vb: VarBuilder) -> Result<Self> {
        assert_eq!(d_model % n_heads, 0);
        Ok(Self {
            ln1: layer_norm(d_model, 1e-5, vb.pp("ln1"))?,
            qkv: linear(d_model, 3 * d_model, vb.pp("qkv"))?,
            out_proj: linear(d_model, d_model, vb.pp("out_proj"))?,
            ln2: layer_norm(d_model, 1e-5, vb.pp("ln2"))?,
            fc1: linear(d_model, 4 * d_model, vb.pp("fc1"))?,
            fc2: linear(4 * d_model, d_model, vb.pp("fc2"))?,
            n_heads,
            head_dim: d_model / n_heads,
        })
    }

    fn attention(&self, x: &Tensor) -> Result<Tensor> {
        let (b, n, d) = x.dims3()?;
        let qkv = self.qkv.forward(x)?; // [B, N, 3 * d_model]

        let q = qkv
            .narrow(2, 0, d)?
            .reshape((b, n, self.n_heads, self.head_dim))?
            .transpose(1, 2)?
            .contiguous()?;
        let k = qkv
            .narrow(2, d, d)?
            .reshape((b, n, self.n_heads, self.head_dim))?
            .transpose(1, 2)?
            .contiguous()?;
        let v = qkv
            .narrow(2, 2 * d, d)?
            .reshape((b, n, self.n_heads, self.head_dim))?
            .transpose(1, 2)?
            .contiguous()?;

        // Self-Attention 2 chiều (không dùng Causal Mask)
        let scale = 1.0 / (self.head_dim as f64).sqrt();
        let scores = (q.matmul(&k.transpose(2, 3)?.contiguous()?)? * scale)?;
        let attn = softmax(&scores, D::Minus1)?;

        let out = attn
            .matmul(&v)?
            .transpose(1, 2)?
            .contiguous()?
            .reshape((b, n, d))?;
        self.out_proj.forward(&out)
    }

    fn forward(&self, x: &Tensor) -> Result<Tensor> {
        // Nhánh 1: Pre-LN Self-Attention + Residual
        let x = (x + self.attention(&self.ln1.forward(x)?)?)?;
        // Nhánh 2: Pre-LN MLP (GELU) + Residual
        let mlp = self
            .fc2
            .forward(&self.fc1.forward(&self.ln2.forward(&x)?)?.gelu()?)?;
        x + mlp
    }
}

/// Mô hình Vision Transformer (ViT) hoàn chỉnh
struct VisionTransformer {
    patch_embed: PatchEmbed,
    cls_token: Tensor, // [1, 1, d_model]
    pos_embed: Tensor, // [1, num_patches + 1, d_model]
    blocks: Vec<VitEncoderBlock>,
    ln_f: LayerNorm,
    head: Linear,
}

impl VisionTransformer {
    fn new(
        img_size: usize,
        patch_size: usize,
        in_chans: usize,
        num_classes: usize,
        d_model: usize,
        n_heads: usize,
        n_layers: usize,
        vb: VarBuilder,
    ) -> Result<Self> {
        let patch_embed = PatchEmbed::new(
            img_size,
            patch_size,
            in_chans,
            d_model,
            vb.pp("patch_embed"),
        )?;
        let seq_len = patch_embed.num_patches + 1; // +1 cho [CLS] token

        let cls_token = vb.get_with_hints(
            (1, 1, d_model),
            "cls_token",
            Init::Randn {
                mean: 0.0,
                stdev: 0.02,
            },
        )?;
        let pos_embed = vb.get_with_hints(
            (1, seq_len, d_model),
            "pos_embed",
            Init::Randn {
                mean: 0.0,
                stdev: 0.02,
            },
        )?;

        let mut blocks = Vec::with_capacity(n_layers);
        for i in 0..n_layers {
            blocks.push(VitEncoderBlock::new(
                d_model,
                n_heads,
                vb.pp(format!("block_{i}")),
            )?);
        }

        let ln_f = layer_norm(d_model, 1e-5, vb.pp("ln_f"))?;
        let head = linear(d_model, num_classes, vb.pp("head"))?;

        Ok(Self {
            patch_embed,
            cls_token,
            pos_embed,
            blocks,
            ln_f,
            head,
        })
    }

    /// Forward: nhận ảnh [B, 3, 64, 64] -> trả về logits phân loại [B, num_classes]
    fn forward(&self, img: &Tensor) -> Result<Tensor> {
        let b = img.dim(0)?;

        // 1. Cắt ảnh thành chuỗi patch: [B, 16, d_model]
        let patches = self.patch_embed.forward(img)?;

        // 2. Ghép [CLS] token vào đầu mỗi ảnh trong batch: [B, 17, d_model]
        let cls = self.cls_token.broadcast_as((b, 1, patches.dim(2)?))?;
        let mut x = Tensor::cat(&[&cls, &patches], 1)?;

        // 3. Cộng Positional Embedding
        x = x.broadcast_add(&self.pos_embed)?;

        // 4. Đưa qua các tầng Transformer Encoder
        for block in &self.blocks {
            x = block.forward(&x)?;
        }
        x = self.ln_f.forward(&x)?;

        // 5. Lấy duy nhất [CLS] token (vị trí 0) để phân loại: [B, d_model] -> [B, num_classes]
        let cls_out = x.narrow(1, 0, 1)?.squeeze(1)?;
        self.head.forward(&cls_out)
    }
}

/// Tạo tập dữ liệu giả lập 3 lớp ảnh RGB 64x64 có nhiễu nền:
///   - Lớp 0: Dải sáng nằm ngang (kênh Đỏ mạnh)
///   - Lớp 1: Dải sáng nằm dọc (kênh Xanh lá mạnh)
///   - Lớp 2: Ô vuông sáng ở tâm ảnh (kênh Xanh dương mạnh)
fn make_synthetic_images(n_per_class: usize, device: &Device) -> Result<(Tensor, Tensor)> {
    let (h, w) = (64usize, 64usize);
    let total = n_per_class * 3;
    let mut imgs = vec![0.0f32; total * 3 * h * w];
    let mut labels = Vec::with_capacity(total);

    for idx in 0..total {
        let cls = idx % 3;
        labels.push(cls as u32);

        for c in 0..3 {
            for r in 0..h {
                for col in 0..w {
                    let pos = ((idx * 3 + c) * h + r) * w + col;
                    let noise = (((pos * 31 + idx * 17) % 100) as f32 / 100.0) * 0.25;
                    let signal = match cls {
                        0 if c == 0 && (24..40).contains(&r) => 0.9,
                        1 if c == 1 && (24..40).contains(&col) => 0.9,
                        2 if c == 2 && (20..44).contains(&r) && (20..44).contains(&col) => 0.9,
                        _ => 0.0,
                    };
                    imgs[pos] = signal + noise;
                }
            }
        }
    }

    let x = Tensor::from_vec(imgs, (total, 3, h, w), device)?;
    let y = Tensor::from_vec(labels, total, device)?;
    Ok((x, y))
}

fn main() -> Result<()> {
    let device = Device::Cpu;
    let (img_size, patch_size, d_model, n_heads, n_layers, num_classes) = (64, 16, 64, 4, 2, 3);

    let varmap = VarMap::new();
    let vb = VarBuilder::from_varmap(&varmap, DType::F32, &device);
    let vit = VisionTransformer::new(
        img_size,
        patch_size,
        3,
        num_classes,
        d_model,
        n_heads,
        n_layers,
        vb.pp("vit"),
    )?;

    let (x, y) = make_synthetic_images(6, &device)?; // 18 ảnh [18, 3, 64, 64]
    let mut opt = AdamW::new(
        varmap.all_vars(),
        ParamsAdamW {
            lr: 0.005,
            ..Default::default()
        },
    )?;

    println!(
        "=== TRAIN ViT PATCH ENCODER (img={img_size}x{img_size}, patch={patch_size}x{patch_size} -> 16 patches + [CLS]) ==="
    );
    for step in 1..=40 {
        let logits = vit.forward(&x)?;
        let loss = loss::cross_entropy(&logits, &y)?;
        opt.backward_step(&loss)?;

        if step == 1 || step % 10 == 0 {
            let acc = logits
                .argmax(D::Minus1)?
                .eq(&y)?
                .to_dtype(DType::F32)?
                .mean_all()?
                .to_scalar::<f32>()?
                * 100.0;
            println!(
                "  Step {:2}: cross_entropy = {:.5} | accuracy = {:5.1}%",
                step,
                loss.to_scalar::<f32>()?,
                acc
            );
        }
    }

    Ok(())
}

// Bước 3: Chạy kiểm chứng
// Bash

// cargo run --release
// Bạn sẽ thấy ViT cắt ảnh 64x64 thành 16 patch 16x16, gom thông tin về [CLS] token và kéo accuracy lên 100.0% chỉ sau vài chục bước.

use std::collections::HashMap;

use candle_core::{safetensors, DType, Device, Result, Tensor};
use candle_nn::{AdamW, Init, Optimizer, ParamsAdamW, VarBuilder, VarMap};

// ============================================================================
// DỰ ÁN 5.1: LORA ADAPTER TRAINER + MERGE SAFETENSORS (CANDLE)
//
// Nguyên lý Low-Rank Adaptation (LoRA):
//   - Một lớp Linear gốc có ma trận trọng số W cỡ [out_dim, in_dim] (rất lớn).
//   - Khi fine-tune, ta ĐÓNG BĂNG W và chỉ học 2 ma trận hạng thấp (rank r << d):
//       A: [r, in_dim]    (khởi tạo ngẫu nhiên chuẩn)
//       B: [out_dim, r]   (khởi tạo TOÀN SỐ 0 -> bước 0 có B @ A = 0)
//   - Công thức Forward:
//       y = x @ W^T + (x @ A^T @ B^T) * (alpha / r)
//   - Khi triển khai (Merge):
//       W_merged = W + (B @ A) * (alpha / r)
//     -> Suy luận chỉ còn 1 phép nhân ma trận y = x @ W_merged^T, tốc độ 100%
//        như mô hình gốc, không tốn thêm chi phí nào!
// ============================================================================

struct LoraLinear {
    base_w: Tensor, // Trọng số gốc ĐÓNG BĂNG: [out_dim, in_dim]
    lora_a: Tensor, // Trọng số LoRA A (có học): [rank, in_dim]
    lora_b: Tensor, // Trọng số LoRA B (có học): [out_dim, rank]
    scaling: f64,   // Hệ số alpha / rank
}

impl LoraLinear {
    fn new(base_w: Tensor, rank: usize, alpha: f64, vb: VarBuilder) -> Result<Self> {
        let (out_dim, in_dim) = base_w.dims2()?;
        // Chỉ lora_a và lora_b được tạo qua VarBuilder -> chỉ 2 tensor này nằm trong VarMap để train
        let lora_a = vb.get_with_hints(
            (rank, in_dim),
            "lora_a",
            Init::Randn {
                mean: 0.0,
                stdev: 0.05,
            },
        )?;
        let lora_b = vb.get_with_hints((out_dim, rank), "lora_b", Init::Const(0.0))?;

        Ok(Self {
            base_w,
            lora_a,
            lora_b,
            scaling: alpha / (rank as f64),
        })
    }

    /// Forward tách 2 nhánh: Base (đóng băng) + LoRA (hạng thấp)
    fn forward(&self, x: &Tensor) -> Result<Tensor> {
        // Nhánh gốc: x [B, in_dim] @ base_w^T [in_dim, out_dim] -> [B, out_dim]
        let base_out = x.matmul(&self.base_w.t()?)?;

        // Nhánh LoRA: (x @ A^T) @ B^T * scaling
        let lora_hidden = x.matmul(&self.lora_a.t()?)?; // [B, rank]
        let lora_out = (lora_hidden.matmul(&self.lora_b.t()?)? * self.scaling)?;

        base_out + lora_out
    }

    /// Gộp trọng số LoRA vào trọng số gốc: W_merged = W + (B @ A) * scaling
    fn merged_weight(&self) -> Result<Tensor> {
        let delta_w = (self.lora_b.matmul(&self.lora_a)? * self.scaling)?;
        &self.base_w + delta_w
    }
}

fn main() -> Result<()> {
    let device = Device::Cpu;
    let (batch, in_dim, out_dim, rank, alpha) = (16, 128, 128, 4, 8.0);

    // 1. Tạo trọng số gốc W giả lập mô hình đã pre-train (KHÔNG đưa vào VarMap)
    let base_w = Tensor::randn(0f32, 0.2, (out_dim, in_dim), &device)?;
    let base_w_snapshot = base_w.clone(); // Lưu bản sao để kiểm chứng W không hề bị đổi sau train

    // 2. Tạo bài toán đích cần fine-tune: mục tiêu chỉ lệch một ma trận hạng thấp so với W gốc
    let true_delta_a = Tensor::randn(0f32, 0.3, (rank, in_dim), &device)?;
    let true_delta_b = Tensor::randn(0f32, 0.3, (out_dim, rank), &device)?;
    let target_w = (&base_w + true_delta_b.matmul(&true_delta_a)?)?;

    let x = Tensor::randn(0f32, 1.0, (batch, in_dim), &device)?;
    let y_target = x.matmul(&target_w.t()?)?;

    // 3. Khởi tạo lớp LoRA (chỉ A và B được đăng ký vào VarMap)
    let varmap = VarMap::new();
    let vb = VarBuilder::from_varmap(&varmap, DType::F32, &device);
    let lora = LoraLinear::new(base_w, rank, alpha, vb.pp("proj"))?;

    let total_base_params = in_dim * out_dim;
    let trainable_params = rank * in_dim + out_dim * rank;
    println!("=== 1. THONG KE THAM SO LORA (in={in_dim}, out={out_dim}, rank={rank}) ===");
    println!("  Base W (dong bang) : {} tham so", total_base_params);
    println!(
        "  LoRA A + B (hoc)   : {} tham so (chi bang {:.1}% so voi full fine-tune)\n",
        trainable_params,
        (trainable_params as f64 / total_base_params as f64) * 100.0
    );

    // 4. Fine-tune chỉ cập nhật lora_a và lora_b
    println!("=== 2. FINE-TUNE LORA ADAPTER (ADAMW) ===");
    let mut opt = AdamW::new(
        varmap.all_vars(),
        ParamsAdamW {
            lr: 0.05,
            ..Default::default()
        },
    )?;

    for step in 1..=80 {
        let pred = lora.forward(&x)?;
        let loss = (pred - &y_target)?.sqr()?.mean_all()?;
        opt.backward_step(&loss)?;

        if step == 1 || step % 20 == 0 {
            println!(
                "  Step {:2}: MSE loss = {:.6}",
                step,
                loss.to_scalar::<f32>()?
            );
        }
    }

    // Kiểm chứng trọng số gốc W hoàn toàn bất biến (diff = 0)
    let base_diff = (&lora.base_w - &base_w_snapshot)?
        .abs()?
        .max_all()?
        .to_scalar::<f32>()?;
    assert!(base_diff == 0.0, "Base weight bi thay doi!");
    println!(
        "  -> Kiem chung dong bang W: max_diff = {:.8} (PASS)\n",
        base_diff
    );

    // 5. Gộp (Merge) thành 1 ma trận duy nhất và lưu ra file .safetensors
    println!("=== 3. MERGE & EXPORT SAFETENSORS ===");
    let merged_w = lora.merged_weight()?;
    let path = "merged_lora.safetensors";

    let mut tensors = HashMap::new();
    tensors.insert("proj.weight".to_string(), merged_w);
    safetensors::save(&tensors, path)?;
    println!("  Da luu trong so da gop tai: {}", path);

    // 6. Đọc lại file .safetensors và kiểm chứng đầu ra khớp 100% với lớp LoRA
    let loaded = safetensors::load(path, &device)?;
    let loaded_w = loaded
        .get("proj.weight")
        .expect("Khong tim thay proj.weight");

    let out_lora = lora.forward(&x)?;
    let out_merged = x.matmul(&loaded_w.t()?)?;
    let merge_diff = (out_lora - out_merged)?
        .abs()?
        .max_all()?
        .to_scalar::<f32>()?;

    println!(
        "  Max diff (LoRA 2 nhanh vs Merged Safetensors) = {:.8}",
        merge_diff
    );
    assert!(merge_diff < 1e-5, "Merge sai lech!");
    println!("  -> PASS: File safetensors da gop cho ket qua khop tuyet doi!");

    Ok(())
}

// Bước 3: Chạy kiểm chứng
// Bash

// cargo run --release
// Bạn sẽ thấy chỉ cần học 6.2% số tham số mà MSE tụt sát về 0.000x, trọng số gốc W giữ nguyên 100%, và file merged_lora.safetensors được xuất ra chạy cho kết quả khớp tuyệt đối với nhánh LoRA.

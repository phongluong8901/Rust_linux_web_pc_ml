use std::f32::consts::PI;

use burn::backend::{Autodiff, NdArray};
use burn::nn::loss::CrossEntropyLossConfig;
use burn::nn::{Linear, LinearConfig, Relu};
use burn::optim::{AdamConfig, GradientsParams, Optimizer};
use burn::prelude::*;
use burn::tensor::TensorData;

// ============================================================================
// DỰ ÁN 8.2: POINTNET 3D POINT CLOUD CLASSIFIER (BURN)
//
// Thách thức cốt lõi của dữ liệu đám mây điểm 3D (LiDAR / Depth Camera):
//   - Đám mây điểm là một TẬP HỢP không có thứ tự (unordered set) gồm N điểm
//     (x, y, z). Nếu đảo vị trí 2 điểm bất kỳ trong mảng, hình dạng vật thể
//     3D không hề thay đổi -> Mạng phải BẤT BIẾN THEO HOÁN VỊ (Permutation Invariant)!
//
// Cách PointNet (Qi et al., 2017) giải quyết:
//   f({p_1, p_2, ..., p_N}) = gamma( MAX_i ( h(p_i) ) )
//   1. h(p_i): Shared MLP (3 -> 32 -> 64 -> 128) xử lý ĐỘC LẬP từng điểm (x,y,z).
//   2. MAX_i : Global Max Pooling dọc theo chiều số điểm N -> hàm đối xứng,
//              xáo trộn thứ tự N điểm kiểu gì thì giá trị max vẫn y hệt!
//   3. gamma : Classification MLP (128 -> 64 -> num_classes) phân loại vật thể.
// ============================================================================

#[derive(Module, Debug)]
struct PointNet<B: Backend> {
    // Shared MLP áp lên từng điểm 3D: [B, N, 3] -> [B, N, 128]
    mlp1: Linear<B>,
    mlp2: Linear<B>,
    mlp3: Linear<B>,

    // Classification Head trên vector đặc trưng toàn cục: [B, 128] -> [B, num_classes]
    cls1: Linear<B>,
    cls2: Linear<B>,

    relu: Relu,
}

impl<B: Backend> PointNet<B> {
    fn new(num_classes: usize, device: &B::Device) -> Self {
        Self {
            mlp1: LinearConfig::new(3, 32).init(device),
            mlp2: LinearConfig::new(32, 64).init(device),
            mlp3: LinearConfig::new(64, 128).init(device),
            cls1: LinearConfig::new(128, 64).init(device),
            cls2: LinearConfig::new(64, num_classes).init(device),
            relu: Relu::new(),
        }
    }

    /// Forward: nhận đám mây điểm `x` [B, N, 3] -> trả về logits [B, num_classes]
    fn forward(&self, x: Tensor<B, 3>) -> Tensor<B, 2> {
        let [b, _n, _] = x.dims();

        // 1. Shared Point-wise MLP (Linear trong Burn tự động chiếu trên chiều cuối)
        let h = self.relu.forward(self.mlp1.forward(x));
        let h = self.relu.forward(self.mlp2.forward(h));
        let h = self.relu.forward(self.mlp3.forward(h)); // [B, N, 128]

        // 2. Hàm đối xứng Global Max Pooling dọc theo chiều điểm (dim = 1)
        //    -> Bất biến hoàn toàn với mọi phép hoán vị thứ tự điểm!
        let global_feat = h.max_dim(1).reshape([b, 128]); // [B, 128]

        // 3. Phân loại vật thể 3D
        let c = self.relu.forward(self.cls1.forward(global_feat));
        self.cls2.forward(c)
    }
}

/// Tạo 1 đám mây gồm `n_points` điểm (x, y, z) cho 3 hình khối 3D:
///   - class 0: Mặt cầu (Sphere) bán kính ~1.0
///   - class 1: Mặt khối lập phương (Cube) cạnh 2.0
///   - class 2: Mặt trụ đứng (Cylinder) bán kính 0.7, cao 2.4
fn sample_shape_points(cls: usize, n_points: usize, seed: usize) -> Vec<f32> {
    let mut pts = Vec::with_capacity(n_points * 3);
    for i in 0..n_points {
        // Tạo 2 tham số giả ngẫu nhiên u, v trong [0, 1] có độ lệch theo `seed`
        let u = ((i * 73 + seed * 19 + 11) % 1000) as f32 / 1000.0;
        let v = ((i * 137 + seed * 31 + 29) % 1000) as f32 / 1000.0;
        let jitter = (((i * 17 + seed * 7) % 100) as f32 / 100.0 - 0.5) * 0.06;

        let (x, y, z) = match cls {
            0 => {
                // Sphere: tọa độ cầu (theta, phi)
                let theta = 2.0 * PI * u;
                let phi = (1.0 - 2.0 * v).acos();
                (phi.sin() * theta.cos(), phi.sin() * theta.sin(), phi.cos())
            }
            1 => {
                // Cube: chọn 1 trong 6 mặt của khối lập phương [-1, 1]^3
                let a = 2.0 * u - 1.0;
                let b = 2.0 * v - 1.0;
                match i % 6 {
                    0 => (1.0, a, b),
                    1 => (-1.0, a, b),
                    2 => (a, 1.0, b),
                    3 => (a, -1.0, b),
                    4 => (a, b, 1.0),
                    _ => (a, b, -1.0),
                }
            }
            _ => {
                // Cylinder: mặt trụ đứng bán kính 0.7, trục Z trong [-1.2, 1.2]
                let theta = 2.0 * PI * u;
                let z_h = 2.4 * v - 1.2;
                (0.7 * theta.cos(), 0.7 * theta.sin(), z_h)
            }
        };

        pts.push(x + jitter);
        pts.push(y + jitter);
        pts.push(z + jitter);
    }
    pts
}

fn make_3d_dataset<B: Backend>(
    n_per_class: usize,
    n_points: usize,
    device: &B::Device,
) -> (Tensor<B, 3>, Tensor<B, 1, Int>) {
    let total = n_per_class * 3;
    let mut data = Vec::with_capacity(total * n_points * 3);
    let mut labels = Vec::with_capacity(total);

    for idx in 0..total {
        let cls = idx % 3;
        data.extend(sample_shape_points(cls, n_points, idx + 1));
        labels.push(cls as i64);
    }

    let x = Tensor::from_data(TensorData::new(data, [total, n_points, 3]), device);
    let y = Tensor::from_data(TensorData::new(labels, [total]), device);
    (x, y)
}

fn main() {
    type MyBackend = Autodiff<NdArray<f32>>;
    let device = Default::default();

    let (n_per_class, n_points, num_classes) = (8, 48, 3);
    let (x, y) = make_3d_dataset::<MyBackend>(n_per_class, n_points, &device);
    let total = n_per_class * num_classes;

    let mut model = PointNet::<MyBackend>::new(num_classes, &device);
    let mut optim = AdamConfig::new().init();
    let ce_loss = CrossEntropyLossConfig::new().init(&device);

    println!(
        "=== 1. TRAIN POINTNET 3D CLASSIFIER ({total} clouds x {n_points} points, 3 shapes) ==="
    );
    for step in 1..=80 {
        let logits = model.forward(x.clone());
        let loss = ce_loss.forward(logits.clone(), y.clone());

        let grads = GradientsParams::from_grads(loss.backward(), &model);
        model = optim.step(0.01, model, grads);

        if step == 1 || step % 20 == 0 {
            let preds = logits.argmax(1).reshape([total]);
            let acc = preds.equal(y.clone()).float().mean().into_scalar() * 100.0;
            println!(
                "  Step {:2}: cross_entropy = {:.5} | accuracy = {:5.1}%",
                step,
                loss.into_scalar(),
                acc
            );
        }
    }

    // ========================================================================
    // 2. KIỂM CHỨNG BẤT BIẾN THEO HOÁN VỊ (PERMUTATION INVARIANCE CHECK)
    //    Lấy 1 đám mây điểm 3D, đảo ngược hoàn toàn thứ tự 48 điểm rồi so sánh
    //    logits đầu ra -> phải giống hệt nhau tuyệt đối!
    // ========================================================================
    println!("\n=== 2. KIEM CHUNG BAT BIEN THEO HOAN VI (SHUFFLE THU TU DIEM) ===");
    let raw_pts = sample_shape_points(2, n_points, 99); // Hình trụ (Cylinder)

    // Đảo ngược thứ tự toàn bộ N điểm (giữ nguyên bộ 3 tọa độ x,y,z của mỗi điểm)
    let mut shuffled_pts = Vec::with_capacity(n_points * 3);
    for i in (0..n_points).rev() {
        shuffled_pts.extend_from_slice(&raw_pts[i * 3..(i + 1) * 3]);
    }

    let cloud_orig =
        Tensor::<MyBackend, 3>::from_data(TensorData::new(raw_pts, [1, n_points, 3]), &device);
    let cloud_shuf =
        Tensor::<MyBackend, 3>::from_data(TensorData::new(shuffled_pts, [1, n_points, 3]), &device);

    let out_orig = model.forward(cloud_orig);
    let out_shuf = model.forward(cloud_shuf);

    let max_diff = (out_orig.clone() - out_shuf).abs().max().into_scalar();
    let pred_cls: Vec<i64> = out_orig
        .argmax(1)
        .reshape([1])
        .into_data()
        .to_vec()
        .unwrap();
    let names = ["Sphere", "Cube", "Cylinder"];

    println!(
        "  Du doan hinh khoi   : {} (dung = Cylinder)",
        names[pred_cls[0] as usize]
    );
    println!("  Max diff (Goc vs Dao thu tu 48 diem) = {:.8}", max_diff);
    assert!(max_diff < 1e-6, "PointNet khong bat bien theo hoan vi!");
    println!("  -> PASS: PointNet bat bien tuyet doi theo thu tu diem 3D!");
}

// Bước 3: Chạy kiểm chứng
// Bash

// cargo run --release
// Bạn sẽ thấy accuracy lên 100.0% rất nhanh, và khi đảo ngược hoàn toàn thứ tự 48 điểm trong đám mây 3D, max_diff = 0.00000000 (PASS).

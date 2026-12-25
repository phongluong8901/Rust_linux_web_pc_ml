use std::fs::File;
use std::io::Write;

use burn::backend::{Autodiff, NdArray};
use burn::nn::{Linear, LinearConfig, Relu};
use burn::optim::{AdamConfig, GradientsParams, Optimizer};
use burn::prelude::*;
use burn::tensor::activation::tanh;
use burn::tensor::TensorData;

// ============================================================================
// DỰ ÁN 9.3: BEHAVIORAL CLONING (BC) POLICY + XUẤT ONNX THUẦN RUST (BURN)
//
// Behavioral Cloning (Học bắt chước):
//   - Thay vì tự thử-sai hàng triệu bước như RL (DQN/SAC), ta thu thập tập
//     quỹ đạo mẫu D = {(s_t, a*_t)} từ một chuyên gia (Expert / Teleop / MPC).
//   - Huấn luyện mạng chính sách pi_theta(s) bằng Supervised Learning:
//       L_BC = mean( || pi_theta(s) - a* ||^2 )
//   - Sau khi train xong, trích xuất trọng số từ Burn và đóng gói thành file
//     `bc_policy.onnx` chuẩn ONNX Opset 13 để triển khai đa nền tảng.
// ============================================================================

struct FastRng {
    state: u64,
}

impl FastRng {
    fn new(seed: u64) -> Self {
        Self { state: seed }
    }
    fn next_u64(&mut self) -> u64 {
        self.state = self
            .state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.state
    }
    fn next_f32(&mut self) -> f32 {
        ((self.next_u64() >> 40) as f32) / ((1u64 << 24) as f32)
    }
}

/// Môi trường điều khiển 2D (Planar Point-Mass):
///   - Trạng thái: [x, y, vx, vy]
///   - Hành động:  [ax, ay] trong [-1.0, 1.0]
struct PlanarEnv {
    s: [f32; 4],
}

impl PlanarEnv {
    fn new(init: [f32; 4]) -> Self {
        Self { s: init }
    }

    fn step(&mut self, action: [f32; 2]) -> [f32; 4] {
        let ax = action[0].clamp(-1.0, 1.0);
        let ay = action[1].clamp(-1.0, 1.0);
        let dt = 0.1f32;

        self.s[2] = (self.s[2] + ax * dt).clamp(-3.0, 3.0);
        self.s[3] = (self.s[3] + ay * dt).clamp(-3.0, 3.0);
        self.s[0] += self.s[2] * dt;
        self.s[1] += self.s[3] * dt;
        self.s
    }
}

/// Bộ điều khiển Chuyên gia (PD Controller + tanh saturation) để sinh dữ liệu mẫu
fn expert_policy(s: [f32; 4]) -> [f32; 2] {
    let kp = 1.4f32;
    let kd = 1.1f32;
    let ax = (-kp * s[0] - kd * s[2]).tanh();
    let ay = (-kp * s[1] - kd * s[3]).tanh();
    [ax, ay]
}

/// Sinh tập quỹ đạo mẫu (Trajectory Dataset) từ Expert
fn collect_expert_trajectories(
    num_episodes: usize,
    ep_len: usize,
    rng: &mut FastRng,
) -> (Vec<f32>, Vec<f32>, usize) {
    let total = num_episodes * ep_len;
    let mut states = Vec::with_capacity(total * 4);
    let mut actions = Vec::with_capacity(total * 2);

    for _ in 0..num_episodes {
        let init = [
            (rng.next_f32() * 2.0 - 1.0) * 2.0,
            (rng.next_f32() * 2.0 - 1.0) * 2.0,
            (rng.next_f32() * 2.0 - 1.0) * 0.8,
            (rng.next_f32() * 2.0 - 1.0) * 0.8,
        ];
        let mut env = PlanarEnv::new(init);
        for _ in 0..ep_len {
            let s = env.s;
            let a = expert_policy(s);
            states.extend_from_slice(&s);
            actions.extend_from_slice(&a);
            env.step(a);
        }
    }
    (states, actions, total)
}

/// Mạng chính sách Behavioral Cloning: 4 -> 32 -> 32 -> 2 (ReLU + Tanh)
#[derive(Module, Debug)]
struct BcPolicyNet<B: Backend> {
    fc1: Linear<B>,
    fc2: Linear<B>,
    fc3: Linear<B>,
    relu: Relu,
}

impl<B: Backend> BcPolicyNet<B> {
    fn new(device: &B::Device) -> Self {
        Self {
            fc1: LinearConfig::new(4, 32).init(device),
            fc2: LinearConfig::new(32, 32).init(device),
            fc3: LinearConfig::new(32, 2).init(device),
            relu: Relu::new(),
        }
    }

    fn forward(&self, x: Tensor<B, 2>) -> Tensor<B, 2> {
        let h = self.relu.forward(self.fc1.forward(x));
        let h = self.relu.forward(self.fc2.forward(h));
        tanh(self.fc3.forward(h))
    }

    fn act(&self, state: [f32; 4], device: &B::Device) -> [f32; 2] {
        let s = Tensor::<B, 2>::from_data(TensorData::new(state.to_vec(), [1, 4]), device);
        let a: Vec<f32> = self.forward(s).into_data().to_vec().unwrap();
        [a[0], a[1]]
    }
}

// ============================================================================
// BỘ XUẤT ONNX THUẦN RUST (PROTOBUF WIRE FORMAT - ONNX IR v7, OPSET 13)
//   - Không cần cài thêm crate ngoài.
//   - Lưu ý: Trong Burn, `Linear.weight` có shape [in_dim, out_dim], khớp thẳng
//     với phép `MatMul(x, W)` + `Add(..., b)` của ONNX mà không cần chuyển vị!
// ============================================================================

fn encode_varint(mut v: u64, out: &mut Vec<u8>) {
    while v >= 0x80 {
        out.push(((v as u8) & 0x7F) | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

fn push_varint_field(field_num: u32, val: u64, out: &mut Vec<u8>) {
    encode_varint(((field_num as u64) << 3) | 0, out); // wire type 0 = varint
    encode_varint(val, out);
}

fn push_bytes_field(field_num: u32, bytes: &[u8], out: &mut Vec<u8>) {
    encode_varint(((field_num as u64) << 3) | 2, out); // wire type 2 = length-delimited
    encode_varint(bytes.len() as u64, out);
    out.extend_from_slice(bytes);
}

fn push_str_field(field_num: u32, s: &str, out: &mut Vec<u8>) {
    push_bytes_field(field_num, s.as_bytes(), out);
}

fn make_tensor_proto(name: &str, dims: &[usize], data: &[f32]) -> Vec<u8> {
    let mut msg = Vec::new();
    // field 1: dims (packed repeated int64)
    let mut dims_buf = Vec::new();
    for &d in dims {
        encode_varint(d as u64, &mut dims_buf);
    }
    push_bytes_field(1, &dims_buf, &mut msg);
    // field 2: data_type = 1 (FLOAT)
    push_varint_field(2, 1, &mut msg);
    // field 8: name
    push_str_field(8, name, &mut msg);
    // field 9: raw_data (little-endian f32 bytes)
    let mut raw = Vec::with_capacity(data.len() * 4);
    for &v in data {
        raw.extend_from_slice(&v.to_le_bytes());
    }
    push_bytes_field(9, &raw, &mut msg);
    msg
}

fn make_node_proto(name: &str, op_type: &str, inputs: &[&str], outputs: &[&str]) -> Vec<u8> {
    let mut msg = Vec::new();
    for &inp in inputs {
        push_str_field(1, inp, &mut msg);
    }
    for &outp in outputs {
        push_str_field(2, outp, &mut msg);
    }
    push_str_field(3, name, &mut msg);
    push_str_field(4, op_type, &mut msg);
    msg
}

fn make_value_info_proto(name: &str, feat_dim: usize) -> Vec<u8> {
    // Dimension 0: dynamic batch ("batch"), Dimension 1: static `feat_dim`
    let mut dim0 = Vec::new();
    push_str_field(2, "batch", &mut dim0);
    let mut dim1 = Vec::new();
    push_varint_field(1, feat_dim as u64, &mut dim1);

    let mut shape = Vec::new();
    push_bytes_field(1, &dim0, &mut shape);
    push_bytes_field(1, &dim1, &mut shape);

    let mut tensor_type = Vec::new();
    push_varint_field(1, 1, &mut tensor_type); // elem_type = FLOAT
    push_bytes_field(2, &shape, &mut tensor_type);

    let mut type_proto = Vec::new();
    push_bytes_field(1, &tensor_type, &mut type_proto);

    let mut vi = Vec::new();
    push_str_field(1, name, &mut vi);
    push_bytes_field(2, &type_proto, &mut vi);
    vi
}

fn export_bc_policy_to_onnx<B: Backend>(
    model: &BcPolicyNet<B>,
    path: &str,
) -> std::io::Result<usize> {
    let extract_linear = |layer: &Linear<B>| -> (Vec<f32>, [usize; 2], Vec<f32>) {
        let w_tensor = layer.weight.val();
        let w_dims = w_tensor.dims();
        let w_data: Vec<f32> = w_tensor.into_data().to_vec().unwrap();
        let b_data: Vec<f32> = layer
            .bias
            .as_ref()
            .expect("Linear layer must have bias")
            .val()
            .into_data()
            .to_vec()
            .unwrap();
        (w_data, w_dims, b_data)
    };

    let (w1, w1_d, b1) = extract_linear(&model.fc1);
    let (w2, w2_d, b2) = extract_linear(&model.fc2);
    let (w3, w3_d, b3) = extract_linear(&model.fc3);

    // Dựng GraphProto: state -> MatMul/Add/Relu -> MatMul/Add/Relu -> MatMul/Add/Tanh -> action
    let mut graph = Vec::new();
    let nodes = [
        make_node_proto("mm1", "MatMul", &["state", "w1"], &["h1_mm"]),
        make_node_proto("add1", "Add", &["h1_mm", "b1"], &["h1_pre"]),
        make_node_proto("relu1", "Relu", &["h1_pre"], &["h1"]),
        make_node_proto("mm2", "MatMul", &["h1", "w2"], &["h2_mm"]),
        make_node_proto("add2", "Add", &["h2_mm", "b2"], &["h2_pre"]),
        make_node_proto("relu2", "Relu", &["h2_pre"], &["h2"]),
        make_node_proto("mm3", "MatMul", &["h2", "w3"], &["h3_mm"]),
        make_node_proto("add3", "Add", &["h3_mm", "b3"], &["logits"]),
        make_node_proto("tanh_out", "Tanh", &["logits"], &["action"]),
    ];
    for n in &nodes {
        push_bytes_field(1, n, &mut graph);
    }
    push_str_field(2, "bc_policy_graph", &mut graph);

    let inits = [
        make_tensor_proto("w1", &w1_d, &w1),
        make_tensor_proto("b1", &[b1.len()], &b1),
        make_tensor_proto("w2", &w2_d, &w2),
        make_tensor_proto("b2", &[b2.len()], &b2),
        make_tensor_proto("w3", &w3_d, &w3),
        make_tensor_proto("b3", &[b3.len()], &b3),
    ];
    for init in &inits {
        push_bytes_field(5, init, &mut graph);
    }

    push_bytes_field(11, &make_value_info_proto("state", 4), &mut graph);
    push_bytes_field(12, &make_value_info_proto("action", 2), &mut graph);

    // Dựng ModelProto (IR version = 7, Opset = 13)
    let mut opset = Vec::new();
    push_varint_field(2, 13, &mut opset);

    let mut model_proto = Vec::new();
    push_varint_field(1, 7, &mut model_proto); // ir_version = 7
    push_str_field(2, "burn-bc-policy-exporter", &mut model_proto);
    push_bytes_field(7, &graph, &mut model_proto);
    push_bytes_field(8, &opset, &mut model_proto);

    let mut f = File::create(path)?;
    f.write_all(&model_proto)?;
    Ok(model_proto.len())
}

fn main() {
    type MyBackend = Autodiff<NdArray<f32>>;
    let device = Default::default();
    let mut rng = FastRng::new(2026);

    // 1. Thu thập 40 quỹ đạo mẫu từ Expert (40 x 30 = 1200 cặp state -> action)
    let (s_vec, a_vec, n_samples) = collect_expert_trajectories(40, 30, &mut rng);
    let states = Tensor::<MyBackend, 2>::from_data(TensorData::new(s_vec, [n_samples, 4]), &device);
    let actions =
        Tensor::<MyBackend, 2>::from_data(TensorData::new(a_vec, [n_samples, 2]), &device);

    // 2. Huấn luyện mạng chính sách bằng Behavioral Cloning (Supervised MSE)
    println!("=== 1. TRAIN BEHAVIORAL CLONING POLICY ({n_samples} mau quy dao Expert) ===");
    let mut policy = BcPolicyNet::<MyBackend>::new(&device);
    let mut optim = AdamConfig::new().init();

    for step in 1..=250 {
        let pred = policy.forward(states.clone());
        let loss = (pred - actions.clone()).powf_scalar(2.0).mean();
        let grads = GradientsParams::from_grads(loss.backward(), &policy);
        policy = optim.step(0.01, policy, grads);

        if step == 1 || step % 50 == 0 {
            println!(
                "  Step {:3}: BC action MSE = {:.6}",
                step,
                loss.into_scalar()
            );
        }
    }

    // 3. Kiểm thử vòng kín (Closed-loop Rollout) từ trạng thái chưa từng thấy
    println!("\n=== 2. KIEM THU VONG KIN: EXPERT vs BC POLICY (BAT DAU TU [1.8, -1.6]) ===");
    let init_state = [1.8f32, -1.6, 0.3, -0.2];
    let mut env_exp = PlanarEnv::new(init_state);
    let mut env_bc = PlanarEnv::new(init_state);

    for _ in 0..40 {
        let a_exp = expert_policy(env_exp.s);
        env_exp.step(a_exp);

        let a_bc = policy.act(env_bc.s, &device);
        env_bc.step(a_bc);
    }

    let dist_exp = (env_exp.s[0].powi(2) + env_exp.s[1].powi(2)).sqrt();
    let dist_bc = (env_bc.s[0].powi(2) + env_bc.s[1].powi(2)).sqrt();
    println!(
        "  Expert    sau 40 buoc -> pos = ({:+.3}, {:+.3}) | khoang cach den tam = {:.4}",
        env_exp.s[0], env_exp.s[1], dist_exp
    );
    println!(
        "  BC Policy sau 40 buoc -> pos = ({:+.3}, {:+.3}) | khoang cach den tam = {:.4}",
        env_bc.s[0], env_bc.s[1], dist_bc
    );

    // 4. Xuất mạng chính sách sang file chuẩn ONNX
    let onnx_path = "bc_policy.onnx";
    let size = export_bc_policy_to_onnx(&policy, onnx_path).expect("Loi ghi file ONNX");
    println!("\n=== 3. XUAT MODEL ONNX THANH CONG ===");
    println!(
        "  File   : {} ({} bytes, ONNX IR v7 / Opset 13)",
        onnx_path, size
    );
    println!("  Input  : \"state\"  [batch, 4] (float32)");
    println!("  Output : \"action\" [batch, 2] (float32)");
}

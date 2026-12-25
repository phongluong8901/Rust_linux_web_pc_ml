use burn::backend::{Autodiff, NdArray};
use burn::nn::{Linear, LinearConfig, Relu};
use burn::optim::{AdamConfig, GradientsParams, Optimizer};
use burn::prelude::*;
use burn::tensor::TensorData;

// ============================================================================
// DỰ ÁN 9.1: DEEP Q-NETWORK (DQN) + REPLAY BUFFER + SOFT TARGET UPDATE (BURN)
//
// 3 trụ cột giúp DQN hội tụ ổn định (khác với Q-Learning dùng mạng nơ-ron thô):
//   1. Experience Replay Buffer:
//      - Lưu các chuyển trạng thái (s, a, r, s', done) vào bộ đệm vòng.
//      - Khi train, bốc ngẫu nhiên mini-batch -> phá tương quan chuỗi thời gian,
//        tái sử dụng dữ liệu nhiều lần.
//   2. Target Network + Soft Update (Polyak Averaging):
//      - Tính giá trị mục tiêu Bellman bằng mạng Target ổn định:
//          y = r + gamma * (1 - done) * max_{a'} Q_target(s', a')
//      - Cập nhật mềm sau mỗi bước:
//          theta_target = tau * theta_online + (1 - tau) * theta_target
//   3. Khám phá Epsilon-Greedy:
//      - Xác suất epsilon: chọn hành động ngẫu nhiên (Explore).
//      - Xác suất 1 - epsilon: chọn argmax_a Q_online(s, a) (Exploit).
// ============================================================================

/// Bộ sinh số giả ngẫu nhiên LCG siêu gọn (không cần cài thêm crate `rand`)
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

    /// Số thực đều trong [0.0, 1.0)
    fn next_f32(&mut self) -> f32 {
        ((self.next_u64() >> 40) as f32) / ((1u64 << 24) as f32)
    }

    /// Số nguyên đều trong [0, max)
    fn next_usize(&mut self, max: usize) -> usize {
        (self.next_u64() as usize) % max
    }
}

/// Môi trường vật lý CartPole-v1 chuẩn (tích phân Euler, dt = 0.02s -> 50 Hz)
struct CartPoleEnv {
    state: [f32; 4], // [x, x_dot, theta, theta_dot]
    steps: usize,
}

impl CartPoleEnv {
    fn new() -> Self {
        Self {
            state: [0.0; 4],
            steps: 0,
        }
    }

    fn reset(&mut self, rng: &mut FastRng) -> [f32; 4] {
        for s in &mut self.state {
            *s = (rng.next_f32() - 0.5) * 0.1; // Khởi tạo lệch nhỏ trong [-0.05, 0.05]
        }
        self.steps = 0;
        self.state
    }

    /// Thực hiện hành động: 0 = đẩy trái (-10N), 1 = đẩy phải (+10N)
    fn step(&mut self, action: usize) -> ([f32; 4], f32, bool) {
        let [mut x, mut x_dot, mut theta, mut theta_dot] = self.state;

        let gravity = 9.8f32;
        let mass_cart = 1.0f32;
        let mass_pole = 0.1f32;
        let total_mass = mass_cart + mass_pole;
        let half_len = 0.5f32;
        let pole_mass_len = mass_pole * half_len;
        let force = if action == 1 { 10.0f32 } else { -10.0f32 };
        let dt = 0.02f32;

        let cos_t = theta.cos();
        let sin_t = theta.sin();

        // Phương trình động lực học con lắc ngược trên xe đẩy
        let temp = (force + pole_mass_len * theta_dot * theta_dot * sin_t) / total_mass;
        let theta_acc = (gravity * sin_t - cos_t * temp)
            / (half_len * (4.0 / 3.0 - mass_pole * cos_t * cos_t / total_mass));
        let x_acc = temp - pole_mass_len * theta_acc * cos_t / total_mass;

        x += dt * x_dot;
        x_dot += dt * x_acc;
        theta += dt * theta_dot;
        theta_dot += dt * theta_acc;

        self.state = [x, x_dot, theta, theta_dot];
        self.steps += 1;

        // Thất bại nếu xe ra khỏi [-2.4, 2.4] hoặc gậy nghiêng quá 12 độ (~0.209 rad)
        let failed = x.abs() > 2.4 || theta.abs() > 0.2094;
        let done = failed || self.steps >= 200;
        let reward = if failed { 0.0 } else { 1.0 };

        (self.state, reward, done)
    }
}

/// Một mẫu kinh nghiệm (Transition) lưu trong Replay Buffer
#[derive(Clone, Copy)]
struct Transition {
    state: [f32; 4],
    action: usize,
    reward: f32,
    next_state: [f32; 4],
    done: bool,
}

/// Experience Replay Buffer dạng bộ đệm vòng (Ring Buffer)
struct ReplayBuffer {
    data: Vec<Transition>,
    capacity: usize,
    pos: usize,
}

impl ReplayBuffer {
    fn new(capacity: usize) -> Self {
        Self {
            data: Vec::with_capacity(capacity),
            capacity,
            pos: 0,
        }
    }

    fn push(&mut self, tr: Transition) {
        if self.data.len() < self.capacity {
            self.data.push(tr);
        } else {
            self.data[self.pos] = tr;
        }
        self.pos = (self.pos + 1) % self.capacity;
    }

    fn len(&self) -> usize {
        self.data.len()
    }

    fn sample(&self, batch_size: usize, rng: &mut FastRng) -> Vec<Transition> {
        let mut batch = Vec::with_capacity(batch_size);
        for _ in 0..batch_size {
            let idx = rng.next_usize(self.data.len());
            batch.push(self.data[idx]);
        }
        batch
    }
}

/// Mạng Q-Network: nhận trạng thái [B, 4] -> ước lượng Q(s, a) cho 2 hành động [B, 2]
#[derive(Module, Debug)]
struct QNet<B: Backend> {
    fc1: Linear<B>,
    fc2: Linear<B>,
    fc3: Linear<B>,
    relu: Relu,
}

impl<B: Backend> QNet<B> {
    fn new(state_dim: usize, hidden_dim: usize, action_dim: usize, device: &B::Device) -> Self {
        Self {
            fc1: LinearConfig::new(state_dim, hidden_dim).init(device),
            fc2: LinearConfig::new(hidden_dim, hidden_dim).init(device),
            fc3: LinearConfig::new(hidden_dim, action_dim).init(device),
            relu: Relu::new(),
        }
    }

    fn forward(&self, x: Tensor<B, 2>) -> Tensor<B, 2> {
        let h = self.relu.forward(self.fc1.forward(x));
        let h = self.relu.forward(self.fc2.forward(h));
        self.fc3.forward(h)
    }

    /// Chọn hành động tham lam (Greedy): argmax_a Q(s, a)
    fn act_greedy(&self, state: [f32; 4], device: &B::Device) -> usize {
        let s = Tensor::<B, 2>::from_data(TensorData::new(state.to_vec(), [1, 4]), device);
        let q_vals: Vec<f32> = self.forward(s).into_data().to_vec().unwrap();
        if q_vals[1] > q_vals[0] {
            1
        } else {
            0
        }
    }
}

/// Cập nhật mềm 1 lớp Linear: target = (1 - tau) * target + tau * online
fn soft_update_linear<B: Backend>(target: &mut Linear<B>, online: &Linear<B>, tau: f32) {
    let w_online = online.weight.val().detach();
    target.weight = target
        .weight
        .clone()
        .map(|w_t| w_t.detach() * (1.0 - tau) + w_online * tau);

    if let (Some(b_t), Some(b_o)) = (&target.bias, &online.bias) {
        let b_online = b_o.val().detach();
        target.bias = Some(
            b_t.clone()
                .map(|bt| bt.detach() * (1.0 - tau) + b_online * tau),
        );
    }
}

/// Cập nhật mềm toàn bộ Target Q-Network theo Online Q-Network
fn soft_update_qnet<B: Backend>(target: &mut QNet<B>, online: &QNet<B>, tau: f32) {
    soft_update_linear(&mut target.fc1, &online.fc1, tau);
    soft_update_linear(&mut target.fc2, &online.fc2, tau);
    soft_update_linear(&mut target.fc3, &online.fc3, tau);
}

fn main() {
    type MyBackend = Autodiff<NdArray<f32>>;
    let device = Default::default();
    let mut rng = FastRng::new(42);

    // Siêu tham số DQN
    let (episodes, batch_size) = (180usize, 32usize);
    let (gamma, tau, lr) = (0.99f32, 0.02f32, 0.003f64);
    let mut epsilon = 1.0f32;
    let eps_min = 0.05f32;
    let eps_decay = 0.975f32;

    let mut online_net = QNet::<MyBackend>::new(4, 64, 2, &device);
    let mut target_net = online_net.clone(); // Khởi tạo Target giống hệt Online
    let mut optim = AdamConfig::new().init();
    let mut buffer = ReplayBuffer::new(10_000);
    let mut env = CartPoleEnv::new();

    println!("=== TRAIN DQN + REPLAY BUFFER + SOFT TARGET UPDATE (CARTPOLE) ===");
    let mut recent_rewards = Vec::new();

    for ep in 1..=episodes {
        let mut state = env.reset(&mut rng);
        let mut ep_reward = 0.0f32;

        loop {
            // 1. Chiến lược Epsilon-Greedy
            let action = if rng.next_f32() < epsilon {
                rng.next_usize(2)
            } else {
                online_net.act_greedy(state, &device)
            };

            // 2. Tương tác môi trường và lưu vào Replay Buffer
            let (next_state, reward, done) = env.step(action);
            buffer.push(Transition {
                state,
                action,
                reward,
                next_state,
                done,
            });
            state = next_state;
            ep_reward += reward;

            // 3. Huấn luyện khi Replay Buffer đủ dữ liệu
            if buffer.len() >= batch_size * 4 {
                let batch = buffer.sample(batch_size, &mut rng);

                let mut s_vec = Vec::with_capacity(batch_size * 4);
                let mut ns_vec = Vec::with_capacity(batch_size * 4);
                let mut a_vec = Vec::with_capacity(batch_size);
                let mut r_vec = Vec::with_capacity(batch_size);
                let mut d_vec = Vec::with_capacity(batch_size);

                for tr in &batch {
                    s_vec.extend_from_slice(&tr.state);
                    ns_vec.extend_from_slice(&tr.next_state);
                    a_vec.push(tr.action as i64);
                    r_vec.push(tr.reward);
                    d_vec.push(if tr.done { 1.0f32 } else { 0.0f32 });
                }

                let states = Tensor::<MyBackend, 2>::from_data(
                    TensorData::new(s_vec, [batch_size, 4]),
                    &device,
                );
                let next_states = Tensor::<MyBackend, 2>::from_data(
                    TensorData::new(ns_vec, [batch_size, 4]),
                    &device,
                );
                let actions = Tensor::<MyBackend, 2, Int>::from_data(
                    TensorData::new(a_vec, [batch_size, 1]),
                    &device,
                );
                let rewards = Tensor::<MyBackend, 2>::from_data(
                    TensorData::new(r_vec, [batch_size, 1]),
                    &device,
                );
                let dones = Tensor::<MyBackend, 2>::from_data(
                    TensorData::new(d_vec, [batch_size, 1]),
                    &device,
                );

                // Q(s, a) từ Online Network
                let q_pred = online_net.forward(states).gather(1, actions); // [B, 1]

                // TD Target từ Target Network (detach để không lan truyền ngược vào Target):
                //   y = r + gamma * (1 - done) * max_{a'} Q_target(s', a')
                let next_q_max = target_net.forward(next_states).detach().max_dim(1); // [B, 1]
                let not_done = Tensor::ones_like(&dones) - dones;
                let td_target = rewards + not_done * next_q_max * gamma;

                // TD Error Loss (MSE)
                let loss = (q_pred - td_target).powf_scalar(2.0).mean();
                let grads = GradientsParams::from_grads(loss.backward(), &online_net);
                online_net = optim.step(lr, online_net, grads);

                // 4. Cập nhật mềm Target Network (Soft Update)
                soft_update_qnet(&mut target_net, &online_net, tau);
            }

            if done {
                break;
            }
        }

        // Giảm dần epsilon sau mỗi tập
        epsilon = (epsilon * eps_decay).max(eps_min);
        recent_rewards.push(ep_reward);
        if recent_rewards.len() > 20 {
            recent_rewards.remove(0);
        }

        if ep == 1 || ep % 30 == 0 {
            let avg: f32 = recent_rewards.iter().sum::<f32>() / (recent_rewards.len() as f32);
            println!(
                "  Episode {:3} | ep_reward = {:5.1} | avg_20 = {:5.1} | epsilon = {:.3} | buffer = {}",
                ep,
                ep_reward,
                avg,
                epsilon,
                buffer.len()
            );
        }
    }

    // ========================================================================
    // KIỂM THỬ CHÍNH SÁCH THUẦN THAM LAM (EPSILON = 0.0) TRÊN 5 TẬP
    // ========================================================================
    println!("\n=== KIEM THU GREEDY POLICY (EPSILON = 0.0) ===");
    let mut eval_sum = 0.0f32;
    for i in 1..=5 {
        let mut s = env.reset(&mut rng);
        let mut r_total = 0.0f32;
        loop {
            let a = online_net.act_greedy(s, &device);
            let (ns, r, done) = env.step(a);
            s = ns;
            r_total += r;
            if done {
                break;
            }
        }
        eval_sum += r_total;
        println!("  Eval #{i}: reward = {:.1} / 200.0", r_total);
    }
    println!("  -> Trung binh Eval: {:.1} / 200.0", eval_sum / 5.0);
}

// Bước 3: Chạy kiểm chứng
// Bash

// cargo run --release
// Bạn sẽ thấy avg_20 tăng dần từ ~15-20 bước (lúc khám phá ngẫu nhiên) lên mức cân bằng tốt trên 150–200 bước khi chính sách DQN hội tụ.

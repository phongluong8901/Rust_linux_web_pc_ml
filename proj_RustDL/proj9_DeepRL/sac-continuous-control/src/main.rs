use std::f32::consts::PI;

use burn::backend::{Autodiff, NdArray};
use burn::nn::{Linear, LinearConfig, Relu};
use burn::optim::{AdamConfig, GradientsParams, Optimizer};
use burn::prelude::*;
use burn::tensor::activation::tanh;
use burn::tensor::{Distribution, TensorData};

// ============================================================================
// DỰ ÁN 9.2: SOFT ACTOR-CRITIC (SAC) — CONTINUOUS CONTROL (BURN)
//
// Tại sao SAC là chuẩn mực cho điều khiển hành động liên tục (Robot / MuJoCo)?
//   - DQN chỉ làm được hành động rời rạc (0, 1, 2...). Khi điều khiển lực motor
//     liên tục a trong [-1, 1], ta không thể tính argmax_a Q(s, a) trực tiếp.
//   - SAC giải quyết bằng 3 cơ chế cốt lõi:
//     1. Squashed Gaussian Policy (Actor):
//          u = mu(s) + sigma(s) * eps,   a = tanh(u)  (Reparameterization Trick)
//          log_pi(a|s) = log N(u; mu, sigma^2) - log(1 - tanh(u)^2 + 1e-6)
//     2. Twin Q-Networks (Critic Q1, Q2) + Soft Target Update:
//          Q_next = min(Q1_target(s', a'), Q2_target(s', a')) - alpha * log_pi(a'|s')
//          y      = r + gamma * (1 - done) * Q_next
//        (Lấy min của 2 mạng Q giúp chặn lỗi ước lượng quá mức - overestimation)
//     3. Maximum Entropy Actor Loss:
//          L_actor = mean( alpha * log_pi(a|s) - min(Q1(s, a), Q2(s, a)) )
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

    fn next_usize(&mut self, max: usize) -> usize {
        (self.next_u64() as usize) % max
    }
}

/// Môi trường điều khiển liên tục 1D (Double Integrator / Servo Target Tracking):
///   - Trạng thái: [x (vị trí), v (vận tốc)]
///   - Hành động liên tục: lực đẩy a trong [-1.0, 1.0]
///   - Mục tiêu: đưa vật về đứng yên tại gốc (x = 0, v = 0) với ít năng lượng nhất.
struct ContinuousControlEnv {
    x: f32,
    v: f32,
    steps: usize,
}

impl ContinuousControlEnv {
    fn new() -> Self {
        Self {
            x: 0.0,
            v: 0.0,
            steps: 0,
        }
    }

    fn reset(&mut self, rng: &mut FastRng) -> [f32; 2] {
        self.x = (rng.next_f32() * 2.0 - 1.0) * 1.5; // x0 trong [-1.5, 1.5]
        self.v = (rng.next_f32() * 2.0 - 1.0) * 0.5; // v0 trong [-0.5, 0.5]
        self.steps = 0;
        [self.x, self.v]
    }

    fn step(&mut self, action: f32) -> ([f32; 2], f32, bool) {
        let a = action.clamp(-1.0, 1.0);
        let dt = 0.1f32;

        // Động lực học vật lý: v_{t+1} = v_t + a * dt, x_{t+1} = x_t + v_{t+1} * dt
        self.v = (self.v + a * dt).clamp(-3.0, 3.0);
        self.x = (self.x + self.v * dt).clamp(-3.0, 3.0);
        self.steps += 1;

        // Phạt bình phương khoảng cách, vận tốc và lực tiêu thụ (LQR reward)
        let reward = -(self.x * self.x + 0.15 * self.v * self.v + 0.02 * a * a);
        let done = self.steps >= 40;
        ([self.x, self.v], reward, done)
    }
}

#[derive(Clone, Copy)]
struct Transition {
    state: [f32; 2],
    action: f32,
    reward: f32,
    next_state: [f32; 2],
    done: bool,
}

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
        (0..batch_size)
            .map(|_| self.data[rng.next_usize(self.data.len())])
            .collect()
    }
}

/// Mạng Actor (Squashed Gaussian Policy): state [B, 2] -> (action [B, 1], log_prob [B, 1])
#[derive(Module, Debug)]
struct GaussianActor<B: Backend> {
    fc1: Linear<B>,
    fc2: Linear<B>,
    mean_head: Linear<B>,
    log_std_head: Linear<B>,
    relu: Relu,
}

impl<B: Backend> GaussianActor<B> {
    fn new(state_dim: usize, hidden_dim: usize, device: &B::Device) -> Self {
        Self {
            fc1: LinearConfig::new(state_dim, hidden_dim).init(device),
            fc2: LinearConfig::new(hidden_dim, hidden_dim).init(device),
            mean_head: LinearConfig::new(hidden_dim, 1).init(device),
            log_std_head: LinearConfig::new(hidden_dim, 1).init(device),
            relu: Relu::new(),
        }
    }

    /// Lấy mẫu hành động có khả vi (Reparameterization Trick) + tính chính xác log_pi(a|s)
    fn sample(&self, state: Tensor<B, 2>) -> (Tensor<B, 2>, Tensor<B, 2>) {
        let h = self.relu.forward(self.fc1.forward(state));
        let h = self.relu.forward(self.fc2.forward(h));

        let mean = self.mean_head.forward(h.clone());
        // Kẹp log_std trong [-4.0, 1.0] để tránh phương sai nổ hoặc sụp về 0
        let log_std = self.log_std_head.forward(h).clamp(-4.0, 1.0);
        let std = log_std.clone().exp();

        // Reparameterization: u = mean + std * eps, với eps ~ N(0, 1)
        let eps = Tensor::random(mean.shape(), Distribution::Normal(0.0, 1.0), &mean.device());
        let u = mean.clone() + std.clone() * eps;
        let action = tanh(u.clone()); // Nén hành động vào [-1, 1]

        // Log mật độ phân phối chuẩn: -0.5 * ((u - mean)/std)^2 - log_std - 0.5*ln(2*pi)
        let log_2pi_half = 0.5 * (2.0 * PI).ln();
        let norm_sq = ((u - mean) / (std + 1e-6)).powf_scalar(2.0);
        let log_prob_u = norm_sq * -0.5 - log_std - log_2pi_half;

        // Hiệu chỉnh Jacobian cho phép biến đổi tanh: -log(1 - tanh(u)^2 + 1e-6)
        let tanh_corr = (Tensor::ones_like(&action) - action.clone().powf_scalar(2.0) + 1e-6).log();
        let log_prob = log_prob_u - tanh_corr;

        (action, log_prob)
    }

    /// Hành động tất định dùng khi kiểm thử (không thêm nhiễu): a = tanh(mean)
    fn act_deterministic(&self, state: [f32; 2], device: &B::Device) -> f32 {
        let s = Tensor::<B, 2>::from_data(TensorData::new(state.to_vec(), [1, 2]), device);
        let h = self.relu.forward(self.fc1.forward(s));
        let h = self.relu.forward(self.fc2.forward(h));
        let a = tanh(self.mean_head.forward(h));
        a.into_data().to_vec::<f32>().unwrap()[0]
    }
}

/// Mạng Critic Q(s, a): nhận concat([state, action]) [B, 3] -> giá trị Q [B, 1]
#[derive(Module, Debug)]
struct QCritic<B: Backend> {
    fc1: Linear<B>,
    fc2: Linear<B>,
    fc3: Linear<B>,
    relu: Relu,
}

impl<B: Backend> QCritic<B> {
    fn new(state_dim: usize, action_dim: usize, hidden_dim: usize, device: &B::Device) -> Self {
        Self {
            fc1: LinearConfig::new(state_dim + action_dim, hidden_dim).init(device),
            fc2: LinearConfig::new(hidden_dim, hidden_dim).init(device),
            fc3: LinearConfig::new(hidden_dim, 1).init(device),
            relu: Relu::new(),
        }
    }

    fn forward(&self, state: Tensor<B, 2>, action: Tensor<B, 2>) -> Tensor<B, 2> {
        let sa = Tensor::cat(vec![state, action], 1);
        let h = self.relu.forward(self.fc1.forward(sa));
        let h = self.relu.forward(self.fc2.forward(h));
        self.fc3.forward(h)
    }
}

fn soft_update_linear<B: Backend>(target: &mut Linear<B>, online: &Linear<B>, tau: f32) {
    let w_o = online.weight.val().detach();
    target.weight = target
        .weight
        .clone()
        .map(|w_t| w_t.detach() * (1.0 - tau) + w_o * tau);
    if let (Some(b_t), Some(b_o)) = (&target.bias, &online.bias) {
        let b_o_val = b_o.val().detach();
        target.bias = Some(
            b_t.clone()
                .map(|bt| bt.detach() * (1.0 - tau) + b_o_val * tau),
        );
    }
}

fn soft_update_critic<B: Backend>(target: &mut QCritic<B>, online: &QCritic<B>, tau: f32) {
    soft_update_linear(&mut target.fc1, &online.fc1, tau);
    soft_update_linear(&mut target.fc2, &online.fc2, tau);
    soft_update_linear(&mut target.fc3, &online.fc3, tau);
}

fn main() {
    type MyBackend = Autodiff<NdArray<f32>>;
    let device = Default::default();
    let mut rng = FastRng::new(123);

    // Siêu tham số SAC
    let (episodes, batch_size) = (100usize, 32usize);
    let (gamma, tau, alpha, lr) = (0.98f32, 0.02f32, 0.1f32, 0.005f64);

    let mut actor = GaussianActor::<MyBackend>::new(2, 64, &device);
    let mut q1 = QCritic::<MyBackend>::new(2, 1, 64, &device);
    let mut q2 = QCritic::<MyBackend>::new(2, 1, 64, &device);
    let mut q1_target = q1.clone();
    let mut q2_target = q2.clone();

    let mut opt_actor = AdamConfig::new().init();
    let mut opt_q1 = AdamConfig::new().init();
    let mut opt_q2 = AdamConfig::new().init();

    let mut buffer = ReplayBuffer::new(10_000);
    let mut env = ContinuousControlEnv::new();

    println!("=== TRAIN SOFT ACTOR-CRITIC (SAC) — TWIN Q + MAX ENTROPY (alpha={alpha}) ===");

    for ep in 1..=episodes {
        let mut state = env.reset(&mut rng);
        let mut ep_reward = 0.0f32;

        loop {
            // 1. Lấy hành động liên tục từ chính sách ngẫu nhiên (hoặc random warmup ở 10 tập đầu)
            let action = if ep <= 10 {
                rng.next_f32() * 2.0 - 1.0
            } else {
                let s_t = Tensor::<MyBackend, 2>::from_data(
                    TensorData::new(state.to_vec(), [1, 2]),
                    &device,
                );
                let (a_t, _) = actor.sample(s_t);
                a_t.into_data().to_vec::<f32>().unwrap()[0]
            };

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

            // 2. Cập nhật Twin Critics + Actor khi buffer đủ dữ liệu
            if buffer.len() >= batch_size * 4 {
                let batch = buffer.sample(batch_size, &mut rng);

                let mut s_vec = Vec::with_capacity(batch_size * 2);
                let mut ns_vec = Vec::with_capacity(batch_size * 2);
                let mut a_vec = Vec::with_capacity(batch_size);
                let mut r_vec = Vec::with_capacity(batch_size);
                let mut d_vec = Vec::with_capacity(batch_size);

                for tr in &batch {
                    s_vec.extend_from_slice(&tr.state);
                    ns_vec.extend_from_slice(&tr.next_state);
                    a_vec.push(tr.action);
                    r_vec.push(tr.reward);
                    d_vec.push(if tr.done { 1.0f32 } else { 0.0f32 });
                }

                let states = Tensor::<MyBackend, 2>::from_data(
                    TensorData::new(s_vec, [batch_size, 2]),
                    &device,
                );
                let next_states = Tensor::<MyBackend, 2>::from_data(
                    TensorData::new(ns_vec, [batch_size, 2]),
                    &device,
                );
                let actions = Tensor::<MyBackend, 2>::from_data(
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

                // --- BƯỚC A: CẬP NHẬT TWIN Q-NETWORKS (Q1, Q2) ---
                // Tính Soft TD Target (detach hoàn toàn khỏi đồ thị Autograd):
                //   y = r + gamma * (1 - done) * (min(Q1_t(s', a'), Q2_t(s', a')) - alpha * log_pi')
                let (next_a, next_logp) = actor.sample(next_states.clone());
                let next_a = next_a.detach();
                let next_logp = next_logp.detach();

                let q1_next = q1_target
                    .forward(next_states.clone(), next_a.clone())
                    .detach();
                let q2_next = q2_target.forward(next_states, next_a).detach();
                let min_q_next = q1_next.min_pair(q2_next) - next_logp * alpha;

                let not_done = Tensor::ones_like(&dones) - dones;
                let td_target = rewards + not_done * min_q_next * gamma;

                let loss_q1 = (q1.forward(states.clone(), actions.clone()) - td_target.clone())
                    .powf_scalar(2.0)
                    .mean();
                let grads_q1 = GradientsParams::from_grads(loss_q1.backward(), &q1);
                q1 = opt_q1.step(lr, q1, grads_q1);

                let loss_q2 = (q2.forward(states.clone(), actions) - td_target)
                    .powf_scalar(2.0)
                    .mean();
                let grads_q2 = GradientsParams::from_grads(loss_q2.backward(), &q2);
                q2 = opt_q2.step(lr, q2, grads_q2);

                // --- BƯỚC B: CẬP NHẬT ACTOR (TỐI ĐA HÓA Q + ENTROPY) ---
                // L_actor = mean( alpha * log_pi(a|s) - min(Q1(s, a), Q2(s, a)) )
                let (pi_a, logp) = actor.sample(states.clone());
                let q1_pi = q1.forward(states.clone(), pi_a.clone());
                let q2_pi = q2.forward(states, pi_a);
                let min_q_pi = q1_pi.min_pair(q2_pi);

                let actor_loss = (logp * alpha - min_q_pi).mean();
                // Chỉ trích gradient và cập nhật cho `actor` (giữ nguyên Q1, Q2)
                let grads_actor = GradientsParams::from_grads(actor_loss.backward(), &actor);
                actor = opt_actor.step(lr, actor, grads_actor);

                // --- BƯỚC C: CẬP NHẬT MỀM TWIN TARGET NETWORKS ---
                soft_update_critic(&mut q1_target, &q1, tau);
                soft_update_critic(&mut q2_target, &q2, tau);
            }

            if done {
                break;
            }
        }

        if ep == 1 || ep % 20 == 0 {
            println!(
                "  Episode {:3} | ep_reward = {:7.2} | final_pos = {:+.3}, final_vel = {:+.3}",
                ep, ep_reward, state[0], state[1]
            );
        }
    }

    // ========================================================================
    // KIỂM THỬ CHÍNH SÁCH TẤT ĐỊNH (DETERMINISTIC EVAL) TỪ VỊ TRÍ LỆCH XA x = +1.4
    // ========================================================================
    println!("\n=== KIEM THU DIEU KHIEN LIEN TUC (BAT DAU TU x = +1.40, v = 0.00) ===");
    env.x = 1.4;
    env.v = 0.0;
    env.steps = 0;
    let mut s = [env.x, env.v];

    for step in 1..=40 {
        let a = actor.act_deterministic(s, &device);
        let (ns, _, _) = env.step(a);
        s = ns;
        if step == 1 || step % 10 == 0 {
            println!(
                "  Step {:2}: action = {:+.3} -> pos = {:+.3}, vel = {:+.3}",
                step, a, s[0], s[1]
            );
        }
    }
}

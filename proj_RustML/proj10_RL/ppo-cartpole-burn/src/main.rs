use burn::backend::{Autodiff, NdArray};
use burn::module::Module;
use burn::nn::{Linear, LinearConfig, Relu};
use burn::optim::{AdamConfig, GradientsParams, Optimizer};
use burn::tensor::{activation, backend::Backend, Tensor, TensorData};
use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};
use std::time::Instant;

type MyBackend = NdArray<f32>;
type MyAutodiff = Autodiff<MyBackend>;

// =========================================================================
// PHẦN 1: MÔI TRƯỜNG VẬT LÝ CARTPOLE-V1 CHUẨN (THUẦN RUST)
// =========================================================================
struct CartPole {
    state: [f32; 4], // [x, x_dot, theta, theta_dot]
    steps: usize,
    rng: StdRng,
}

impl CartPole {
    fn new(seed: u64) -> Self {
        let mut env = Self {
            state: [0.0; 4],
            steps: 0,
            rng: StdRng::seed_from_u64(seed),
        };
        env.reset();
        env
    }

    fn reset(&mut self) -> [f32; 4] {
        for v in &mut self.state {
            *v = self.rng.gen_range(-0.05..0.05);
        }
        self.steps = 0;
        self.state
    }

    fn step(&mut self, action: usize) -> ([f32; 4], f32, bool) {
        let gravity = 9.8f32;
        let masscart = 1.0f32;
        let masspole = 0.1f32;
        let total_mass = masscart + masspole;
        let length = 0.5f32; // nửa chiều dài thanh
        let polemass_length = masspole * length;
        let force = if action == 1 { 10.0f32 } else { -10.0f32 };
        let tau = 0.02f32; // 50 Hz

        let [x, x_dot, theta, theta_dot] = self.state;
        let cos_t = theta.cos();
        let sin_t = theta.sin();

        let temp = (force + polemass_length * theta_dot * theta_dot * sin_t) / total_mass;
        let theta_acc = (gravity * sin_t - cos_t * temp)
            / (length * (4.0 / 3.0 - masspole * cos_t * cos_t / total_mass));
        let x_acc = temp - polemass_length * theta_acc * cos_t / total_mass;

        self.state = [
            x + tau * x_dot,
            x_dot + tau * x_acc,
            theta + tau * theta_dot,
            theta_dot + tau * theta_acc,
        ];
        self.steps += 1;

        let x_limit = 2.4f32;
        let theta_limit = 12.0f32 * std::f32::consts::PI / 180.0;
        let done =
            self.state[0].abs() > x_limit || self.state[2].abs() > theta_limit || self.steps >= 500;

        let reward = if done && self.steps < 500 { 0.0 } else { 1.0 };
        (self.state, reward, done)
    }
}

// =========================================================================
// PHẦN 2: MẠNG ACTOR-CRITIC BẰNG BURN
// =========================================================================
#[derive(Module, Debug)]
struct ActorCritic<B: Backend> {
    fc1: Linear<B>,
    fc2: Linear<B>,
    actor_head: Linear<B>,
    critic_head: Linear<B>,
    act: Relu,
}

impl<B: Backend> ActorCritic<B> {
    fn new(device: &B::Device) -> Self {
        Self {
            fc1: LinearConfig::new(4, 64).init(device),
            fc2: LinearConfig::new(64, 64).init(device),
            actor_head: LinearConfig::new(64, 2).init(device),
            critic_head: LinearConfig::new(64, 1).init(device),
            act: Relu::new(),
        }
    }

    // Trả về (logits [B, 2], values [B, 1])
    fn forward(&self, x: Tensor<B, 2>) -> (Tensor<B, 2>, Tensor<B, 2>) {
        let h = self.act.forward(self.fc1.forward(x));
        let h = self.act.forward(self.fc2.forward(h));
        (
            self.actor_head.forward(h.clone()),
            self.critic_head.forward(h),
        )
    }
}

// =========================================================================
// PHẦN 3: TÍNH GAE (GENERALIZED ADVANTAGE ESTIMATION)
// =========================================================================
fn compute_gae(
    rewards: &[f32],
    values: &[f32],
    dones: &[bool],
    next_value: f32,
    gamma: f32,
    lambda: f32,
) -> (Vec<f32>, Vec<f32>) {
    let n = rewards.len();
    let mut advantages = vec![0.0f32; n];
    let mut returns = vec![0.0f32; n];
    let mut gae = 0.0f32;

    for t in (0..n).rev() {
        let non_terminal = if dones[t] { 0.0 } else { 1.0 };
        let v_next = if t + 1 < n { values[t + 1] } else { next_value };
        let delta = rewards[t] + gamma * v_next * non_terminal - values[t];
        gae = delta + gamma * lambda * non_terminal * gae;
        advantages[t] = gae;
        returns[t] = gae + values[t];
    }

    // Chuẩn hóa Advantage về mean=0, std=1 để cập nhật ổn định hơn
    let mean = advantages.iter().sum::<f32>() / n.max(1) as f32;
    let var = advantages
        .iter()
        .map(|&a| (a - mean) * (a - mean))
        .sum::<f32>()
        / n.max(1) as f32;
    let std = (var + 1e-8).sqrt();
    for a in &mut advantages {
        *a = (*a - mean) / std;
    }

    (advantages, returns)
}

fn main() {
    let device = Default::default();
    let mut model = ActorCritic::<MyAutodiff>::new(&device);
    let mut optim = AdamConfig::new().init();

    let mut env = CartPole::new(42);
    let mut rng = StdRng::seed_from_u64(123);

    let total_updates = 60;
    let rollout_steps = 256;
    let ppo_epochs = 4;
    let lr = 3e-3;
    let clip_eps = 0.2f32;
    let gamma = 0.99f32;
    let gae_lambda = 0.95f32;

    println!("================ PPO-CARTPOLE-BURN ================");
    let t0 = Instant::now();
    let mut state = env.reset();

    for update in 1..=total_updates {
        let mut obs_buf = Vec::with_capacity(rollout_steps * 4);
        let mut act_buf = Vec::with_capacity(rollout_steps);
        let mut old_logp_buf = Vec::with_capacity(rollout_steps);
        let mut rew_buf = Vec::with_capacity(rollout_steps);
        let mut val_buf = Vec::with_capacity(rollout_steps);
        let mut done_buf = Vec::with_capacity(rollout_steps);

        let mut ep_rewards = Vec::new();
        let mut cur_ep_rew = 0.0f32;

        // 1. Thu thập dữ liệu Rollout theo policy hiện tại
        for _ in 0..rollout_steps {
            let x = Tensor::<MyAutodiff, 2>::from_data(
                TensorData::new(state.to_vec(), [1, 4]),
                &device,
            );
            let (logits, val) = model.forward(x);
            let probs = activation::softmax(logits, 1)
                .to_data()
                .to_vec::<f32>()
                .unwrap();
            let v = val.to_data().to_vec::<f32>().unwrap()[0];

            let action = if rng.r#gen::<f32>() < probs[0] { 0 } else { 1 };
            let logp = probs[action].max(1e-8).ln();

            let (next_state, reward, done) = env.step(action);
            obs_buf.extend_from_slice(&state);
            act_buf.push(action);
            old_logp_buf.push(logp);
            rew_buf.push(reward);
            val_buf.push(v);
            done_buf.push(done);

            cur_ep_rew += reward;
            if done {
                ep_rewards.push(cur_ep_rew);
                cur_ep_rew = 0.0;
                state = env.reset();
            } else {
                state = next_state;
            }
        }

        // Giá trị bootstrap cho trạng thái cuối rollout
        let last_x =
            Tensor::<MyAutodiff, 2>::from_data(TensorData::new(state.to_vec(), [1, 4]), &device);
        let (_, last_val) = model.forward(last_x);
        let next_value = last_val.to_data().to_vec::<f32>().unwrap()[0];

        let (advantages, returns) =
            compute_gae(&rew_buf, &val_buf, &done_buf, next_value, gamma, gae_lambda);

        // Tạo mask one-hot [N, 2] cho hành động đã chọn
        let n = rollout_steps;
        let mut act_onehot = vec![0.0f32; n * 2];
        for (i, &a) in act_buf.iter().enumerate() {
            act_onehot[i * 2 + a] = 1.0;
        }

        let obs_t = Tensor::<MyAutodiff, 2>::from_data(TensorData::new(obs_buf, [n, 4]), &device);
        let act_mask =
            Tensor::<MyAutodiff, 2>::from_data(TensorData::new(act_onehot, [n, 2]), &device);
        let old_logp_t =
            Tensor::<MyAutodiff, 1>::from_data(TensorData::new(old_logp_buf, [n]), &device);
        let adv_t = Tensor::<MyAutodiff, 1>::from_data(TensorData::new(advantages, [n]), &device);
        let ret_t = Tensor::<MyAutodiff, 1>::from_data(TensorData::new(returns, [n]), &device);

        // 2. Cập nhật PPO Clipped Surrogate Objective qua `ppo_epochs` vòng
        for _ in 0..ppo_epochs {
            let (logits, values) = model.forward(obs_t.clone());
            let log_probs_all = activation::log_softmax(logits, 1);
            let new_logp = (log_probs_all * act_mask.clone())
                .sum_dim(1)
                .squeeze::<1>(1);

            let ratio = (new_logp - old_logp_t.clone()).exp();
            let surr1 = ratio.clone() * adv_t.clone();
            let surr2 = ratio.clamp(1.0 - clip_eps, 1.0 + clip_eps) * adv_t.clone();
            let policy_loss = -surr1.min_pair(surr2).mean();

            let values_1d = values.squeeze::<1>(1);
            let value_loss = (values_1d - ret_t.clone()).powf_scalar(2.0).mean();

            let total_loss = policy_loss + value_loss * 0.5;
            let grads = total_loss.backward();
            let grads = GradientsParams::from_grads(grads, &model);
            model = optim.step(lr, model, grads);
        }

        if update % 10 == 0 || update == 1 {
            let avg_rew = if ep_rewards.is_empty() {
                cur_ep_rew
            } else {
                ep_rewards.iter().sum::<f32>() / ep_rewards.len() as f32
            };
            println!(
                "Update {:>2}/{total_updates} | Avg Episode Reward: {:>6.1} | Elapsed: {:.1}s",
                update,
                avg_rew,
                t0.elapsed().as_secs_f32()
            );
        }
    }

    println!("===================================================");
}

// 3. Chạy và kiểm chứng trên PowerShell
// cargo run --release

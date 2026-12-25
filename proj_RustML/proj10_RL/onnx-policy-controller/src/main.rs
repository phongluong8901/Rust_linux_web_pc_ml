use ort::session::Session;
use ort::value::TensorRef;
use std::error::Error;
use std::path::Path;
use std::time::{Duration, Instant};
use tokio::time::{interval, MissedTickBehavior};

// =========================================================================
// PHẦN 1: TRẠNG THÁI CẢM BIẾN & LỆNH ĐIỀU KHIỂN CÓ RÀNG BUỘC AN TOÀN
// =========================================================================
#[derive(Debug, Clone, Copy)]
struct SensorState {
    obs: [f32; 4], // [pos, vel, angle, ang_vel]
    tick: u64,
}

struct SafetyShield {
    max_cmd: f32,
    max_delta: f32,
    prev_cmd: f32,
    clamp_count: u64,
}

impl SafetyShield {
    fn new(max_cmd: f32, max_delta: f32) -> Self {
        Self {
            max_cmd,
            max_delta,
            prev_cmd: 0.0,
            clamp_count: 0,
        }
    }

    fn sanitize(&mut self, raw_cmd: f32) -> f32 {
        let mut cmd = if raw_cmd.is_finite() { raw_cmd } else { 0.0 };
        let delta = cmd - self.prev_cmd;

        if delta.abs() > self.max_delta {
            cmd = self.prev_cmd + delta.signum() * self.max_delta;
            self.clamp_count += 1;
        }
        if cmd.abs() > self.max_cmd {
            cmd = cmd.clamp(-self.max_cmd, self.max_cmd);
            self.clamp_count += 1;
        }

        self.prev_cmd = cmd;
        cmd
    }
}

// =========================================================================
// PHẦN 2: BỘ NẠP POLICY ONNX (FALLBACK LQR/PD NẾU CHƯA CÓ FILE)
// =========================================================================
struct PolicyRunner {
    session: Option<Session>,
}

impl PolicyRunner {
    fn new(model_path: &str) -> Result<Self, Box<dyn Error>> {
        let session = if Path::new(model_path).exists() {
            let env = ort::init().build()?;
            Some(Session::builder(&env)?.commit_from_file(model_path)?)
        } else {
            None
        };
        Ok(Self { session })
    }

    fn act(&mut self, obs: &[f32; 4]) -> Result<f32, Box<dyn Error>> {
        if let Some(sess) = self.session.as_mut() {
            let input_ref = TensorRef::from_array_view(([1usize, 4usize], obs.as_slice()))?;
            let outputs = sess.run(ort::inputs!["obs" => input_ref])?;
            let (_, data) = outputs[0].try_extract_tensor::<f32>()?;
            Ok(data.first().copied().unwrap_or(0.0))
        } else {
            // Phản hồi tuyến tính mẫu cho bài toán cân bằng
            let cmd = -0.8 * obs[0] - 1.2 * obs[1] - 6.5 * obs[2] - 1.8 * obs[3];
            Ok(cmd)
        }
    }
}

// =========================================================================
// PHẦN 3: VÒNG LẶP ĐIỀU KHIỂN TẦN SỐ CAO (100–200 HZ)
// =========================================================================
#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let hz: u64 = std::env::args()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(100);
    let total_ticks: u64 = hz * 3; // Chạy 3 giây
    let period = Duration::from_secs_f64(1.0 / hz as f64);
    let model_path = "policy.onnx";

    println!("================ ONNX-POLICY-CONTROLLER ================");
    println!(
        "Rate: {hz} Hz ({:.2} ms/tick) | Mode: {}",
        period.as_secs_f64() * 1000.0,
        if Path::new(model_path).exists() {
            "ONNX (policy.onnx)"
        } else {
            "Linear Fallback"
        }
    );

    let mut runner = PolicyRunner::new(model_path)?;
    let mut shield = SafetyShield::new(1.0, 0.25);

    let mut ticker = interval(period);
    ticker.set_missed_tick_behavior(MissedTickBehavior::Burst);

    let mut latencies_us = Vec::with_capacity(total_ticks as usize);
    let mut state = SensorState {
        obs: [0.05, 0.0, 0.12, -0.04],
        tick: 0,
    };
    let mut last_cmd = 0.0f32;

    for _ in 0..total_ticks {
        ticker.tick().await;
        state.tick += 1;

        // Mô phỏng nhiễu cảm biến nhẹ
        let jitter_angle = ((state.tick % 17) as f32 - 8.0) * 0.004;
        state.obs[2] = (state.obs[2] * 0.96 + jitter_angle).clamp(-0.35, 0.35);
        state.obs[3] = (state.obs[3] * 0.94 + last_cmd * 0.08).clamp(-1.5, 1.5);
        state.obs[1] = (state.obs[1] * 0.95 + state.obs[3] * 0.02).clamp(-2.0, 2.0);
        state.obs[0] = (state.obs[0] + state.obs[1] * period.as_secs_f32()).clamp(-2.4, 2.4);

        let t0 = Instant::now();
        let raw_cmd = runner.act(&state.obs)?;
        let safe_cmd = shield.sanitize(raw_cmd);
        latencies_us.push(t0.elapsed().as_micros() as u64);
        last_cmd = safe_cmd;
    }

    latencies_us.sort_unstable();
    let n = latencies_us.len().max(1);
    let avg_us = latencies_us.iter().sum::<u64>() as f64 / n as f64;
    let p99_us = latencies_us[(n * 99) / 100];
    let max_us = latencies_us[n - 1];

    println!(
        "[DONE] {total_ticks} ticks | avg = {avg_us:.1} us | p99 = {p99_us} us | max = {max_us} us"
    );
    println!(
        "[SHIELD] Safety clamps = {} | Final obs = [{:.3}, {:.3}, {:.3}, {:.3}] | cmd = {last_cmd:+.3}",
        shield.clamp_count, state.obs[0], state.obs[1], state.obs[2], state.obs[3]
    );
    println!("========================================================");
    Ok(())
}

// 3. Chạy và kiểm chứng
// # Mặc định 100 Hz (300 ticks):
// cargo run --release

// # Thử 200 Hz:
// cargo run --release -- 200

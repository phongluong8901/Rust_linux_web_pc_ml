use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};
use std::time::Instant;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Cell {
    Start,
    Goal,
    Hole,
    Frozen,
}

#[derive(Clone, Copy)]
enum Algo {
    QLearning,
    Sarsa,
}

struct GridEnv {
    rows: usize,
    cols: usize,
    grid: Vec<Cell>,
    start: usize,
    slip_prob: f64,
}

impl GridEnv {
    fn frozen_lake_4x4(slip_prob: f64) -> Self {
        let layout = [
            "SFFF", "FHFH", "FFFG", // Đặt Goal ở (3, 3) bên dưới cho chuẩn 4x4
        ];
        let _ = layout;
        let rows = 4;
        let cols = 4;
        let cells = [
            Cell::Start,
            Cell::Frozen,
            Cell::Frozen,
            Cell::Frozen,
            Cell::Frozen,
            Cell::Hole,
            Cell::Frozen,
            Cell::Hole,
            Cell::Frozen,
            Cell::Frozen,
            Cell::Frozen,
            Cell::Hole,
            Cell::Hole,
            Cell::Frozen,
            Cell::Frozen,
            Cell::Goal,
        ];
        Self {
            rows,
            cols,
            grid: cells.to_vec(),
            start: 0,
            slip_prob,
        }
    }

    fn step(&self, state: usize, action: usize, rng: &mut StdRng) -> (usize, f64, bool) {
        let actual_action = if rng.r#gen::<f64>() < self.slip_prob {
            // Trượt ngang 90 độ so với hướng chọn
            match action {
                0 | 1 => {
                    if rng.r#gen::<bool>() {
                        2
                    } else {
                        3
                    }
                }
                _ => {
                    if rng.r#gen::<bool>() {
                        0
                    } else {
                        1
                    }
                }
            }
        } else {
            action
        };

        let r = state / self.cols;
        let c = state % self.cols;
        let (nr, nc) = match actual_action {
            0 => (r.saturating_sub(1), c),        // Up
            1 => ((r + 1).min(self.rows - 1), c), // Down
            2 => (r, c.saturating_sub(1)),        // Left
            _ => (r, (c + 1).min(self.cols - 1)), // Right
        };
        let next = nr * self.cols + nc;

        match self.grid[next] {
            Cell::Goal => (next, 1.0, true),
            Cell::Hole => (next, -1.0, true),
            _ => (next, -0.02, false), // Phạt nhẹ mỗi bước để ép tìm đường ngắn
        }
    }
}

fn select_action(q: &[f64], state: usize, eps: f64, rng: &mut StdRng) -> usize {
    if rng.r#gen::<f64>() < eps {
        rng.gen_range(0..4)
    } else {
        let base = state * 4;
        (0..4)
            .max_by(|&a, &b| q[base + a].total_cmp(&q[base + b]))
            .unwrap_or(0)
    }
}

fn train(env: &GridEnv, algo: Algo, episodes: usize, seed: u64) -> (Vec<f64>, f64) {
    let n_states = env.rows * env.cols;
    let mut q = vec![0.0f64; n_states * 4];
    let mut rng = StdRng::seed_from_u64(seed);

    let alpha = 0.15;
    let gamma = 0.98;
    let mut eps = 1.0;
    let eps_min = 0.05;
    let eps_decay = 0.9992;

    let mut recent_success = 0usize;
    let eval_window = 500usize;

    for ep in 0..episodes {
        let mut s = env.start;
        let mut a = select_action(&q, s, eps, &mut rng);

        for _ in 0..100 {
            let (s_next, r, done) = env.step(s, a, &mut rng);
            let a_next = select_action(&q, s_next, eps, &mut rng);

            let target = if done {
                r
            } else {
                let next_val = match algo {
                    Algo::QLearning => (0..4)
                        .map(|act| q[s_next * 4 + act])
                        .fold(f64::NEG_INFINITY, f64::max),
                    Algo::Sarsa => q[s_next * 4 + a_next],
                };
                r + gamma * next_val
            };

            let idx = s * 4 + a;
            q[idx] += alpha * (target - q[idx]);

            s = s_next;
            a = a_next;
            if done {
                if ep + eval_window >= episodes && r > 0.5 {
                    recent_success += 1;
                }
                break;
            }
        }
        eps = (eps * eps_decay).max(eps_min);
    }

    let success_rate = recent_success as f64 / eval_window as f64 * 100.0;
    (q, success_rate)
}

fn render_policy(env: &GridEnv, q: &[f64], title: &str, success_rate: f64) {
    let arrows = ['^', 'v', '<', '>'];
    println!("\n[{title}] Ty le cham dich (500 ep cuoi): {success_rate:.1}%");
    for r in 0..env.rows {
        print!("  ");
        for c in 0..env.cols {
            let idx = r * env.cols + c;
            let glyph = match env.grid[idx] {
                Cell::Goal => 'G',
                Cell::Hole => 'H',
                Cell::Start => 'S',
                Cell::Frozen => {
                    let best_a = (0..4)
                        .max_by(|&a, &b| q[idx * 4 + a].total_cmp(&q[idx * 4 + b]))
                        .unwrap_or(0);
                    arrows[best_a]
                }
            };
            let v_max = (0..4)
                .map(|a| q[idx * 4 + a])
                .fold(f64::NEG_INFINITY, f64::max);
            print!("{glyph}({v_max:+5.2}) ");
        }
        println!();
    }
}

fn main() {
    let env = GridEnv::frozen_lake_4x4(0.10);
    let episodes = 10_000;

    println!("================ TABULAR-Q-LEARNING-GRID ================");
    let t0 = Instant::now();
    let (q_learn, sr_q) = train(&env, Algo::QLearning, episodes, 42);
    let (q_sarsa, sr_s) = train(&env, Algo::Sarsa, episodes, 42);
    println!(
        "Huan luyen {episodes} episodes x 2 thuat toan trong {:.2} ms",
        t0.elapsed().as_secs_f64() * 1000.0
    );

    render_policy(&env, &q_learn, "Q-LEARNING (Off-policy)", sr_q);
    render_policy(&env, &q_sarsa, "SARSA (On-policy)", sr_s);
    println!("=========================================================");
}

// 3. Chạy và kiểm chứng
// cargo run --release

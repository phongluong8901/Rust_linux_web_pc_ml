use polars::prelude::*;
use std::collections::VecDeque;
use tokio::sync::mpsc;
use tokio::time::{sleep, Duration};

// =========================================================================
// PHẦN 1: CẤU TRÚC SỰ KIỆN ĐẾN TỪ LUỒNG (RAW EVENT) & ĐẶC TRƯNG ĐẦU RA
// =========================================================================
#[derive(Debug, Clone)]
struct SensorEvent {
    seq_id: usize,
    value: f64, // Ví dụ: độ trễ API (ms) hoặc nhiệt độ động cơ (°C)
}

#[derive(Debug)]
struct FeatureSnapshot {
    seq_id: usize,
    raw_value: f64,
    rolling_mean: f64,
    rolling_std: f64,
    z_score: f64,
    is_anomaly: bool,
}

// =========================================================================
// PHẦN 2: BỘ TÍNH ĐẶC TRƯNG CỬA SỔ TRƯỢT (SLIDING WINDOW ENGINE)
// Giữ tối đa `window_size` giá trị gần nhất trong `VecDeque` (O(1) khi thêm/bớt)
// =========================================================================
struct RollingFeatureEngine {
    window_size: usize,
    buffer: VecDeque<f64>,
}

impl RollingFeatureEngine {
    fn new(window_size: usize) -> Self {
        Self {
            window_size,
            buffer: VecDeque::with_capacity(window_size + 1),
        }
    }

    // Nạp 1 giá trị mới vào cửa sổ trượt và tính ngay bộ đặc trưng bằng Polars
    fn push_and_compute(&mut self, event: &SensorEvent) -> FeatureSnapshot {
        // 1. Đẩy mẫu mới vào cuối cửa sổ; nếu tràn kích thước thì bỏ mẫu cũ nhất ở đầu
        self.buffer.push_back(event.value);
        if self.buffer.len() > self.window_size {
            self.buffer.pop_front();
        }

        // 2. Gom các phần tử trong cửa sổ thành Polars Series để tính thống kê
        let slice: Vec<f64> = self.buffer.iter().copied().collect();
        let series = Series::new("val".into(), &slice);

        let rolling_mean = series.mean().unwrap_or(event.value);
        // `std(1)` tính độ lệch chuẩn mẫu (ddof = 1); khi mới có 1 phần tử thì trả về 0.0
        let rolling_std = series.std(1).unwrap_or(0.0);

        // 3. Tính Z-Score = (x - mean) / std (tránh chia cho 0 khi std quá nhỏ)
        let z_score = if rolling_std > 1e-6 {
            (event.value - rolling_mean) / rolling_std
        } else {
            0.0
        };

        // Gắn cờ bất thường nếu lệch quá 2.2 độ lệch chuẩn (và cửa sổ đã đủ ít nhất 5 mẫu)
        let is_anomaly = self.buffer.len() >= 5 && z_score.abs() > 2.2;

        FeatureSnapshot {
            seq_id: event.seq_id,
            raw_value: event.value,
            rolling_mean,
            rolling_std,
            z_score,
            is_anomaly,
        }
    }
}

// =========================================================================
// PHẦN 3: CHẠY LUỒNG PRODUCER -> CHANNEL -> CONSUMER BẰNG TOKIO
// =========================================================================
#[tokio::main]
async fn main() {
    let window_size = 10;
    let total_events = 30;

    // Tạo kênh truyền bất đồng bộ có bộ đệm 64 sự kiện (backpressure tự động)
    let (tx, mut rx) = mpsc::channel::<SensorEvent>(64);

    println!("================ STREAMING-FEATURE-STORE (STEP 1) ================");
    println!("Window size: {window_size} | Tong su kien gia lap: {total_events}");
    println!("------------------------------------------------------------------");
    println!(
        "{:<6} | {:>8} | {:>10} | {:>9} | {:>8} | {}",
        "Seq", "Raw Val", "Roll Mean", "Roll Std", "Z-Score", "Status"
    );
    println!("------------------------------------------------------------------");

    // TASK 1 (PRODUCER): Giả lập cảm biến gửi dữ liệu liên tục mỗi 80ms
    // Cố tình chèn 2 cú sốc (spike) tại seq #15 và #25 để kiểm tra cảnh báo Z-Score
    let producer = tokio::spawn(async move {
        for seq in 1..=total_events {
            let base = 50.0 + ((seq as f64 * 0.7).sin()) * 2.5;
            let value = match seq {
                15 => 78.5, // Cú sốc tăng đột biến!
                25 => 22.0, // Cú sốc tụt đột biến!
                _ => base,
            };

            let event = SensorEvent { seq_id: seq, value };
            if tx.send(event).await.is_err() {
                break; // Consumer đã đóng kênh
            }
            sleep(Duration::from_millis(80)).await;
        }
        // Khi `tx` bị drop ở cuối task, kênh tự đóng -> Consumer tự thoát vòng lặp `while let`
    });

    // TASK 2 (CONSUMER): Nhận từng sự kiện và tính đặc trưng thời gian thực
    let mut engine = RollingFeatureEngine::new(window_size);

    while let Some(event) = rx.recv().await {
        let feat = engine.push_and_compute(&event);
        let status = if feat.is_anomaly {
            "!!! ANOMALY SPIKE !!!"
        } else {
            "normal"
        };

        println!(
            "#{:<5} | {:>8.2} | {:>10.2} | {:>9.2} | {:>+8.2} | {}",
            feat.seq_id,
            feat.raw_value,
            feat.rolling_mean,
            feat.rolling_std,
            feat.z_score,
            status
        );
    }

    let _ = producer.await;
    println!("==================================================================");
}

// 4. Chạy và kiểm chứng trên PowerShell
// cargo run --release


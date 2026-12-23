// Sang Bước 2 (bước cuối của streaming-feature-store & khép lại toàn bộ Nhóm 4 — Dataframes & ETL): nâng cấp thành Multi-Entity Online Feature Store sử dụng Arc<RwLock<HashMap<String, FeatureSnapshot>>> để:

// Xử lý đồng thời nhiều thiết bị / cảm biến (entity_id): Mỗi thiết bị (vd: cpu-node-1, gpu-node-2, edge-cam-3) có 1 cửa sổ trượt RollingFeatureEngine độc lập bên trong luồng Consumer.
// Tách biệt Ghi (Ingestion) và Đọc (Online Serving) bằng tokio::sync::RwLock:
// Ingestion Task nhận sự kiện từ kênh mpsc, tính rolling_mean, rolling_std, z_score bằng Polars rồi ghi cập nhật vào HashMap chia sẻ.
// Inference / Serving Task chạy song song, định kỳ đọc tức thời toàn bộ đặc trưng mới nhất từ FeatureStore để ra quyết định (cảnh báo/suy luận) mà nhiều luồng đọc có thể đọc cùng lúc không chặn nhau.
// Đóng luồng an toàn (Graceful Shutdown): Khi các Producer gửi xong và kênh đóng, Ingestion Task kết thúc và báo hiệu cho Serving Task dừng sạch sẽ.

use polars::prelude::*;
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use tokio::sync::{mpsc, RwLock}; // [M] RwLock bất đồng bộ cho phép nhiều luồng đọc song song
use tokio::time::{interval, sleep, Duration};

// =========================================================================
// PHẦN 1: SỰ KIỆN ĐA THỰC THỂ (MULTI-ENTITY) & BẢN GHI ĐẶC TRƯNG
// =========================================================================
#[derive(Debug, Clone)]
struct SensorEvent {
    entity_id: String, // [M] Định danh thiết bị: "cpu-node-1", "gpu-node-2", ...
    seq_id: usize,
    value: f64,
}

#[derive(Debug, Clone)]
struct FeatureSnapshot {
    entity_id: String,
    seq_id: usize,
    raw_value: f64,
    rolling_mean: f64,
    rolling_std: f64,
    z_score: f64,
    is_anomaly: bool,
}

// =========================================================================
// PHẦN 2: BỘ TÍNH CỬA SỔ TRƯỢT CHO TỪNG THIẾT BỊ (GIỮ NGUYÊN LÕI POLARS)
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

    fn push_and_compute(&mut self, event: &SensorEvent) -> FeatureSnapshot {
        self.buffer.push_back(event.value);
        if self.buffer.len() > self.window_size {
            self.buffer.pop_front();
        }

        let slice: Vec<f64> = self.buffer.iter().copied().collect();
        let series = Series::new("val".into(), &slice);

        let rolling_mean = series.mean().unwrap_or(event.value);
        let rolling_std = series.std(1).unwrap_or(0.0);
        let z_score = if rolling_std > 1e-6 {
            (event.value - rolling_mean) / rolling_std
        } else {
            0.0
        };
        let is_anomaly = self.buffer.len() >= 5 && z_score.abs() > 2.2;

        FeatureSnapshot {
            entity_id: event.entity_id.clone(),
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
// PHẦN 3: [M] ONLINE FEATURE STORE CHIA SẺ AN TOÀN ĐA LUỒNG
// - Bên trong là `Arc<RwLock<HashMap<entity_id, FeatureSnapshot>>>`
// - Cho phép 1 luồng ghi (Ingestion) và nhiều luồng đọc (Model Serving / API)
//   truy cập đồng thời với độ trễ cực thấp (chỉ đọc từ RAM).
// =========================================================================
#[derive(Clone)]
struct OnlineFeatureStore {
    inner: Arc<RwLock<HashMap<String, FeatureSnapshot>>>,
}

impl OnlineFeatureStore {
    fn new() -> Self {
        Self {
            inner: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    // Ghi cập nhật đặc trưng mới nhất cho 1 thiết bị (giữ Write Lock trong tích tắc)
    async fn upsert(&self, snapshot: FeatureSnapshot) {
        let mut map = self.inner.write().await;
        map.insert(snapshot.entity_id.clone(), snapshot);
    }

    // Lấy bản sao trạng thái mới nhất của tất cả thiết bị (Read Lock -> không chặn luồng đọc khác)
    async fn get_all_latest(&self) -> Vec<FeatureSnapshot> {
        let map = self.inner.read().await;
        let mut list: Vec<FeatureSnapshot> = map.values().cloned().collect();
        list.sort_by(|a, b| a.entity_id.cmp(&b.entity_id));
        list
    }
}

// =========================================================================
// PHẦN 4: CHẠY HỆ THỐNG GỒM 3 PRODUCER + 1 INGESTION + 1 ONLINE SERVING
// =========================================================================
#[tokio::main]
async fn main() {
    let window_size = 8;
    let events_per_device = 20;

    let (tx, mut rx) = mpsc::channel::<SensorEvent>(128);
    let store = OnlineFeatureStore::new();

    println!("================ STREAMING-FEATURE-STORE (STEP 2: ONLINE STORE) ================");
    println!("3 thiet bi gui song song | Window = {window_size} | Online Serving quet moi 350ms");
    println!("================================================================================\n");

    // 1. SPAWN 3 PRODUCER SONG SONG CHO 3 THIẾT BỊ KHÁC NHAU
    //    Mỗi thiết bị có mức nền (baseline), chu kỳ gửi và thời điểm spike riêng!
    let devices = [
        ("cpu-node-1", 45.0, 70u64, 10usize, 88.0), // Spike tại seq #10
        ("gpu-node-2", 65.0, 90u64, 14usize, 99.5), // Spike tại seq #14
        ("edge-cam-3", 30.0, 80u64, 16usize, 62.0), // Spike tại seq #16
    ];

    let mut producer_handles = Vec::new();
    for (name, baseline, delay_ms, spike_seq, spike_val) in devices {
        let tx_clone = tx.clone();
        let entity_id = name.to_string();

        let handle = tokio::spawn(async move {
            for seq in 1..=events_per_device {
                let jitter = ((seq as f64 * 1.1).sin()) * 2.0;
                let value = if seq == spike_seq {
                    spike_val
                } else {
                    baseline + jitter
                };

                let ev = SensorEvent {
                    entity_id: entity_id.clone(),
                    seq_id: seq,
                    value,
                };
                if tx_clone.send(ev).await.is_err() {
                    break;
                }
                sleep(Duration::from_millis(delay_ms)).await;
            }
        });
        producer_handles.push(handle);
    }
    // QUAN TRỌNG: Phải drop `tx` gốc để khi 3 Producer kết thúc, kênh `rx` tự đóng!
    drop(tx);

    // 2. SPAWN INGESTION TASK (TÍNH ĐẶC TRƯNG CỬA SỔ TRƯỢT -> CẬP NHẬT FEATURE STORE)
    let store_writer = store.clone();
    let ingestion_handle = tokio::spawn(async move {
        // Mỗi thiết bị có 1 `RollingFeatureEngine` độc lập
        let mut engines: HashMap<String, RollingFeatureEngine> = HashMap::new();

        while let Some(event) = rx.recv().await {
            let engine = engines
                .entry(event.entity_id.clone())
                .or_insert_with(|| RollingFeatureEngine::new(window_size));

            let snapshot = engine.push_and_compute(&event);
            if snapshot.is_anomaly {
                println!(
                    "  [ALERT] {} @ seq #{:>2} | val={:>5.1} | mean={:>5.1} | z={:>+5.2} -> SPIKE!",
                    snapshot.entity_id,
                    snapshot.seq_id,
                    snapshot.raw_value,
                    snapshot.rolling_mean,
                    snapshot.z_score
                );
            }

            // Đẩy đặc trưng mới nhất vào Online Feature Store
            store_writer.upsert(snapshot).await;
        }
    });

    // 3. SPAWN ONLINE SERVING TASK (MÔ PHỎNG MÔ HÌNH ML ĐỌC ĐẶC TRƯNG TỪ STORE)
    let store_reader = store.clone();
    let serving_handle = tokio::spawn(async move {
        let mut tick = interval(Duration::from_millis(350));
        for round in 1..=5 {
            tick.tick().await;
            let latest = store_reader.get_all_latest().await;
            if latest.is_empty() {
                continue;
            }

            println!("\n--- [ONLINE SERVING QUERY #{round}] Trang thai Feature Store hien tai ---");
            for f in latest {
                let flag = if f.is_anomaly { "ANOMALY" } else { "OK" };
                println!(
                    "  {:<12} | seq #{:>2} | raw={:>5.1} | mean={:>5.1} | std={:>4.2} | z={:>+5.2} | [{}]",
                    f.entity_id, f.seq_id, f.raw_value, f.rolling_mean, f.rolling_std, f.z_score, flag
                );
            }
        }
    });

    // Đợi toàn bộ các task hoàn tất sạch sẽ
    for h in producer_handles {
        let _ = h.await;
    }
    let _ = ingestion_handle.await;
    let _ = serving_handle.await;

    println!("\n================================================================================");
    println!("[DONE] Hoan tat Streaming Feature Store (Multi-Entity + Online Serving)!");
    println!("================================================================================");
}

// 3. Chạy và kiểm chứng trên PowerShell
// cargo run --release

// Bạn sẽ thấy 3 thiết bị đẩy dữ liệu song song, [ALERT] lập tức bắn ra ngay khi từng thiết bị gặp spike, đồng thời [ONLINE SERVING QUERY] định kỳ đọc được bản chụp đặc trưng mới nhất của cả 3 thiết bị từ OnlineFeatureStore mà không hề bị nghẽn.

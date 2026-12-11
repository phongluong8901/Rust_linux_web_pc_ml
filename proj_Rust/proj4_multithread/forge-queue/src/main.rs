// Sang Bước 3 của forge-queue: Retry Exponential Backoff (
// 100
// ms
// →
// 200
// ms
// →
// 400
// ms
// 100ms→200ms→400ms) & Dead-Letter Queue (forge_dlq.jsonl).

// Cơ chế mới ở Bước 3:
// Retry Exponential Backoff: Khi một job bị lỗi (fail_attempts_left > 0 hoặc timeout), thay vì bỏ luôn ngay lập tức, Worker giảm số lượt thử còn lại, ngủ theo cấp số nhân (100ms * 2^attempt:
// 100
// ms
// →
// 200
// ms
// →
// 400
// ms
// 100ms→200ms→400ms) rồi đẩy lại chính job đó vào hàng đợi để chạy lại (vẫn đi qua Semaphore & select! timeout).

// Dead-Letter Queue (DLQ): Nếu job đã hết sạch lượt retry mà vẫn lỗi/quá hạn, Worker chuyển nó sang kênh DLQ (dlq_tx) và ghi 1 dòng JSONL vào file forge_dlq.jsonl (lưu job_id, payload, reason, retries_used) để kiểm tra hoặc replay sau.
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH}; // [MỚI] Lấy timestamp khi ghi DLQ
use tokio::fs::OpenOptions; // [MỚI] Ghi file JSONL bất đồng bộ trên Tokio
use tokio::io::AsyncWriteExt; // [MỚI] `write_all` bất đồng bộ
use tokio::sync::{mpsc, Semaphore};

const DLQ_FILE_PATH: &str = "forge_dlq.jsonl"; // [MỚI] File Dead-Letter Queue chuẩn JSONL

#[derive(Debug, Clone)]
struct Job {
    id: u64,
    payload: String,
    work_ms: u64,
    is_heavy: bool,
    timeout_ms: u64,
    retries_left: u8, // [MỚI] Số lần còn được thử lại nếu lỗi hoặc timeout
    attempt: u8,      // [MỚI] Lần chạy hiện tại (0 = lần đầu, 1 = retry lần 1, ...)
    sim_fail: bool,   // [MỚI] Cờ mô phỏng lỗi tác vụ để test cơ chế Retry & DLQ
}

enum JobOutcome {
    Success,
    Failed(String),
}

struct QueueMetrics {
    submitted: AtomicUsize,
    backpressured_waits: AtomicUsize,
    completed: AtomicUsize,
    retried: AtomicUsize, // [MỚI] Tổng số lần đẩy job đi retry
    dlq_sent: AtomicUsize, // [MỚI] Tổng số job rơi vào Dead-Letter Queue
}

// [MỚI] Ghi 1 bản ghi job thất bại vĩnh viễn vào `forge_dlq.jsonl`
async fn push_to_dlq(
    dlq_tx: &mpsc::Sender<String>,
    job: &Job,
    reason: &str,
    metrics: &QueueMetrics,
) {
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);

    let line = format!(
        "{{\"ts\":{},\"job_id\":{},\"payload\":\"{}\",\"attempt\":{},\"reason\":\"{}\"}}\n",
        ts, job.id, job.payload, job.attempt, reason
    );

    let _ = dlq_tx.send(line).await;
    metrics.dlq_sent.fetch_add(1, Ordering::Relaxed);
}

// [MỚI] Task nền chuyên nhận log DLQ và ghi nối đuôi ra đĩa (tách I/O file khỏi Worker)
async fn run_dlq_writer(mut dlq_rx: mpsc::Receiver<String>) {
    let Ok(mut file) = OpenOptions::new()
        .create(true)
        .append(true)
        .open(DLQ_FILE_PATH)
        .await
    else {
        return;
    };

    while let Some(line) = dlq_rx.recv().await {
        let _ = file.write_all(line.as_bytes()).await;
    }
}

async fn execute_with_limits(
    worker_id: usize,
    job: &Job,
    heavy_sem: &Semaphore,
) -> JobOutcome {
    let _permit = if job.is_heavy {
        match heavy_sem.acquire().await {
            Ok(p) => Some(p),
            Err(_) => return JobOutcome::Failed("semaphore_closed".to_string()),
        }
    } else {
        None
    };

    let work_fut = tokio::time::sleep(Duration::from_millis(job.work_ms));
    let timeout_fut = tokio::time::sleep(Duration::from_millis(job.timeout_ms));

    tokio::pin!(work_fut);
    tokio::pin!(timeout_fut);

    tokio::select! {
        _ = &mut work_fut => {
            if job.sim_fail {
                JobOutcome::Failed("simulated_handler_error".to_string())
            } else {
                JobOutcome::Success
            }
        }
        _ = &mut timeout_fut => {
            JobOutcome::Failed(format!("timeout_after_{}ms", job.timeout_ms))
        }
    }
}

async fn run_producer(tx: mpsc::Sender<Job>, metrics: Arc<QueueMetrics>, total_jobs: u64) {
    for id in 1..=total_jobs {
        let is_heavy = id % 3 == 0;
        // Job #7 bị timeout (350ms > 150ms); Job #12 luôn lỗi handler để rớt vào DLQ sau 2 lần retry
        let (work_ms, timeout_ms, sim_fail, retries_left) = match id {
            7 => (350, 150, false, 2),
            12 => (50, 200, true, 2),
            _ if is_heavy => (160, 300, false, 1),
            _ => (60, 200, false, 1),
        };

        let job = Job {
            id,
            payload: format!("task_data_{}", id),
            work_ms,
            is_heavy,
            timeout_ms,
            retries_left,
            attempt: 0,
            sim_fail,
        };

        let permit = match tx.reserve().await {
            Ok(permit) => permit,
            Err(_) => break,
        };

        if tx.capacity() == 0 {
            let waits = metrics.backpressured_waits.fetch_add(1, Ordering::Relaxed) + 1;
            println!(
                "  [Backpressure] Queue day -> Producer tam dung o Job #{} (lan #{})",
                id, waits
            );
        }

        permit.send(job);
        metrics.submitted.fetch_add(1, Ordering::Relaxed);
    }
    println!("[Producer] Da day du {} job goc vao queue.", total_jobs);
}

async fn run_worker(
    worker_id: usize,
    rx: Arc<tokio::sync::Mutex<mpsc::Receiver<Job>>>,
    retry_tx: mpsc::Sender<Job>, // [MỚI] Kênh đẩy job lỗi lại vào queue sau exponential backoff
    dlq_tx: mpsc::Sender<String>, // [MỚI] Kênh đẩy job hết lượt retry vào Dead-Letter Queue
    heavy_sem: Arc<Semaphore>,
    metrics: Arc<QueueMetrics>,
) {
    loop {
        let job = {
            let mut guard = rx.lock().await;
            guard.recv().await
        };

        let Some(mut job) = job else {
            println!("[Worker #{}] Kenh da dong & het job -> dung.", worker_id);
            break;
        };

        match execute_with_limits(worker_id, &job, &heavy_sem).await {
            JobOutcome::Success => {
                metrics.completed.fetch_add(1, Ordering::Relaxed);
                println!(
                    "  [Worker #{}] Xong Job #{} (attempt={}) [{}ms]",
                    worker_id, job.id, job.attempt, job.work_ms
                );
            }
            JobOutcome::Failed(reason) => {
                if job.retries_left > 0 {
                    // [MỚI] Exponential Backoff: 100ms * 2^attempt (100ms, 200ms, 400ms...)
                    let backoff_ms = 100u64.saturating_mul(1u64 << job.attempt.min(6));
                    job.retries_left -= 1;
                    job.attempt += 1;
                    metrics.retried.fetch_add(1, Ordering::Relaxed);

                    println!(
                        "  [Worker #{}] Job #{} loi ({}) -> Backoff {}ms roi retry lan #{} (con {} lan)",
                        worker_id, job.id, reason, backoff_ms, job.attempt, job.retries_left
                    );

                    tokio::time::sleep(Duration::from_millis(backoff_ms)).await;
                    let _ = retry_tx.send(job).await;
                } else {
                    // [MỚI] Hết lượt retry -> chuyển sang Dead-Letter Queue
                    println!(
                        "  [Worker #{}] Job #{} -> DEAD-LETTER QUEUE ({}) sau {} attempt",
                        worker_id, job.id, reason, job.attempt
                    );
                    push_to_dlq(&dlq_tx, &job, &reason, &metrics).await;
                }
            }
        }
    }
}

#[tokio::main]
async fn main() {
    const QUEUE_CAPACITY: usize = 8;
    const TOTAL_JOBS: u64 = 16;
    const NUM_WORKERS: usize = 4;
    const MAX_HEAVY_CONCURRENCY: usize = 2;

    let start = Instant::now();
    let (tx, rx) = mpsc::channel::<Job>(QUEUE_CAPACITY);
    let (dlq_tx, dlq_rx) = mpsc::channel::<String>(128); // [MỚI] Kênh nội bộ ghi DLQ
    let rx = Arc::new(tokio::sync::Mutex::new(rx));
    let heavy_sem = Arc::new(Semaphore::new(MAX_HEAVY_CONCURRENCY));

    let metrics = Arc::new(QueueMetrics {
        submitted: AtomicUsize::new(0),
        backpressured_waits: AtomicUsize::new(0),
        completed: AtomicUsize::new(0),
        retried: AtomicUsize::new(0),
        dlq_sent: AtomicUsize::new(0),
    });

    println!(
        "[forge-queue] Queue cap={} | {} Workers | Retry Exponential Backoff + DLQ ({})\n",
        QUEUE_CAPACITY, NUM_WORKERS, DLQ_FILE_PATH
    );

    let dlq_handle = tokio::spawn(run_dlq_writer(dlq_rx)); // [MỚI] Bật writer ghi file DLQ

    let mut worker_handles = Vec::with_capacity(NUM_WORKERS);
    for wid in 0..NUM_WORKERS {
        let rx_c = Arc::clone(&rx);
        let retry_tx_c = tx.clone(); // [MỚI] Worker dùng clone `tx` để đẩy job retry quay lại queue
        let dlq_tx_c = dlq_tx.clone();
        let sem_c = Arc::clone(&heavy_sem);
        let m_c = Arc::clone(&metrics);
        worker_handles.push(tokio::spawn(run_worker(
            wid,
            rx_c,
            retry_tx_c,
            dlq_tx_c,
            sem_c,
            m_c,
        )));
    }

    // Drop bản `tx` và `dlq_tx` ở main để kênh chỉ đóng khi Producer + toàn bộ Worker kết thúc
    let prod_tx = tx.clone();
    drop(tx);
    drop(dlq_tx);

    let prod_handle = tokio::spawn(run_producer(prod_tx, Arc::clone(&metrics), TOTAL_JOBS));
    prod_handle.await.unwrap();

    for h in worker_handles {
        h.await.unwrap();
    }

    dlq_handle.await.unwrap(); // [MỚI] Đợi ghi xong toàn bộ dòng DLQ xuống đĩa

    println!(
        "\n[forge-queue] Xong trong {:.2}s | Completed: {} | Retried: {} | DLQ: {} | Backpressure: {}",
        start.elapsed().as_secs_f64(),
        metrics.completed.load(Ordering::Relaxed),
        metrics.retried.load(Ordering::Relaxed),
        metrics.dlq_sent.load(Ordering::Relaxed),
        metrics.backpressured_waits.load(Ordering::Relaxed),
    );
}

// Chạy thử Bước 3 & kiểm tra file DLQ:
// PowerShell


// cargo run
// Get-Content .\forge_dlq.jsonl
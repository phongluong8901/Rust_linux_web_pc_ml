// Backpressure đã hoạt động đúng nhịp: Producer đẩy tới Job #8 thì kênh đầy (cap=8), tự hãm tốc 10 lần chờ 3 Worker giải phóng slot rồi mới bơm tiếp tới Job #20.
// Sang Bước 2 của forge-queue: Giới hạn job nặng đồng thời bằng tokio::sync::Semaphore + Timeout từng job bằng tokio::select!.

// Cơ chế mới ở Bước 2:
// tokio::sync::Semaphore (MAX_HEAVY_CONCURRENCY = 2): Nếu job là loại nặng (is_heavy = true), Worker phải xin .acquire().await 1 permit từ Semaphore (và giữ _permit suốt lúc chạy job để tự động trả lại khi ra khỏi scope). Nhờ vậy dù có 6 Worker nhưng chỉ tối đa 2 job nặng chạy cùng lúc, tránh làm quá tải CPU/IO/DB.

// tokio::select! + tokio::time::sleep: Chạy song song tác vụ xử lý job với bộ đếm thời gian (timeout_ms). Nhánh nào hoàn tất trước sẽ thắng; nếu quá hạn (timeout), job bị hủy an toàn và ghi nhận trạng thái TimedOut thay vì treo luồng.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, Semaphore}; // [MỚI] Thêm Semaphore để giới hạn số job nặng chạy đồng thời

#[derive(Debug, Clone)]
struct Job {
    id: u64,
    payload: String,
    work_ms: u64,
    is_heavy: bool,   // [MỚI] Đánh dấu job nặng cần xin permit từ Semaphore
    timeout_ms: u64,  // [MỚI] Giới hạn thời gian tối đa cho phép 1 job chạy
}

struct QueueMetrics {
    submitted: AtomicUsize,
    backpressured_waits: AtomicUsize,
    completed: AtomicUsize,
    timed_out: AtomicUsize, // [MỚI] Đếm số job bị quá hạn (timeout) qua `tokio::select!`
}

// [MỚI] Thực thi 1 job kèm `Semaphore` (nếu là job nặng) và `tokio::select!` (chống treo quá `timeout_ms`)
async fn execute_with_limits(
    worker_id: usize,
    job: &Job,
    heavy_sem: &Semaphore,
    metrics: &QueueMetrics,
) {
    // Xin permit nếu là job nặng; `_permit` sống hết scope hàm nên tự nhả khi hàm kết thúc
    let _permit = if job.is_heavy {
        match heavy_sem.acquire().await {
            Ok(p) => Some(p),
            Err(_) => return,
        }
    } else {
        None
    };

    let work_fut = tokio::time::sleep(Duration::from_millis(job.work_ms));
    let timeout_fut = tokio::time::sleep(Duration::from_millis(job.timeout_ms));

    tokio::pin!(work_fut);
    tokio::pin!(timeout_fut);

    // Chạy đua giữa hoàn tất công việc và hết giờ (`timeout_ms`)
    tokio::select! {
        _ = &mut work_fut => {
            metrics.completed.fetch_add(1, Ordering::Relaxed);
            println!(
                "  [Worker #{}] Xong Job #{} ({}) [heavy={}, {}ms]",
                worker_id, job.id, job.payload, job.is_heavy, job.work_ms
            );
        }
        _ = &mut timeout_fut => {
            metrics.timed_out.fetch_add(1, Ordering::Relaxed);
            println!(
                "  [Worker #{}] TIMEOUT Job #{} ({}) sau {}ms (can {}ms)!",
                worker_id, job.id, job.payload, job.timeout_ms, job.work_ms
            );
        }
    }
}

async fn run_producer(tx: mpsc::Sender<Job>, metrics: Arc<QueueMetrics>, total_jobs: u64) {
    for id in 1..=total_jobs {
        let is_heavy = id % 3 == 0;
        // Job #7 và #14 cố tình đặt work_ms (350ms) > timeout_ms (150ms) để test `tokio::select!` timeout
        let (work_ms, timeout_ms) = if id % 7 == 0 {
            (350, 150)
        } else if is_heavy {
            (180, 300)
        } else {
            (60, 200)
        };

        let job = Job {
            id,
            payload: format!("task_data_{}", id),
            work_ms,
            is_heavy,
            timeout_ms,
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
    println!("[Producer] Da day du {} job vao queue.", total_jobs);
}

async fn run_worker(
    worker_id: usize,
    rx: Arc<tokio::sync::Mutex<mpsc::Receiver<Job>>>,
    heavy_sem: Arc<Semaphore>, // [MỚI]
    metrics: Arc<QueueMetrics>,
) {
    loop {
        let job = {
            let mut guard = rx.lock().await;
            guard.recv().await
        };

        match job {
            Some(job) => {
                execute_with_limits(worker_id, &job, &heavy_sem, &metrics).await;
            }
            None => {
                println!("[Worker #{}] Kenh da dong & het job -> dung.", worker_id);
                break;
            }
        }
    }
}

#[tokio::main]
async fn main() {
    const QUEUE_CAPACITY: usize = 8;
    const TOTAL_JOBS: u64 = 20;
    const NUM_WORKERS: usize = 4;
    const MAX_HEAVY_CONCURRENCY: usize = 2; // [MỚI] Tối đa 2 job nặng chạy cùng lúc

    let start = Instant::now();
    let (tx, rx) = mpsc::channel::<Job>(QUEUE_CAPACITY);
    let rx = Arc::new(tokio::sync::Mutex::new(rx));
    let heavy_sem = Arc::new(Semaphore::new(MAX_HEAVY_CONCURRENCY)); // [MỚI]

    let metrics = Arc::new(QueueMetrics {
        submitted: AtomicUsize::new(0),
        backpressured_waits: AtomicUsize::new(0),
        completed: AtomicUsize::new(0),
        timed_out: AtomicUsize::new(0),
    });

    println!(
        "[forge-queue] Queue cap={} | {} Workers | Max Heavy={} | {} Jobs\n",
        QUEUE_CAPACITY, NUM_WORKERS, MAX_HEAVY_CONCURRENCY, TOTAL_JOBS
    );

    let mut worker_handles = Vec::with_capacity(NUM_WORKERS);
    for wid in 0..NUM_WORKERS {
        let rx_c = Arc::clone(&rx);
        let sem_c = Arc::clone(&heavy_sem);
        let m_c = Arc::clone(&metrics);
        worker_handles.push(tokio::spawn(run_worker(wid, rx_c, sem_c, m_c)));
    }

    let prod_handle = tokio::spawn(run_producer(tx, Arc::clone(&metrics), TOTAL_JOBS));
    prod_handle.await.unwrap();

    for h in worker_handles {
        h.await.unwrap();
    }

    println!(
        "\n[forge-queue] Xong {} jobs trong {:.2}s | Completed: {} | TimedOut: {} | Backpressure: {}",
        TOTAL_JOBS,
        start.elapsed().as_secs_f64(),
        metrics.completed.load(Ordering::Relaxed),
        metrics.timed_out.load(Ordering::Relaxed),
        metrics.backpressured_waits.load(Ordering::Relaxed),
    );
}

// Chạy thử Bước 2:
// PowerShell


// cargo run
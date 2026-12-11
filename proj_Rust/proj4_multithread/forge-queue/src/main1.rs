// Bước 1: Bounded Queue & Backpressure (src/main.rs)

// Nhập các kiểu bộ đếm nguyên tử từ thư viện chuẩn `std::sync::atomic` để cập nhật thống kê an toàn đa luồng.
use std::sync::atomic::{AtomicUsize, Ordering};
// Nhập `Arc` để chia sẻ quyền sở hữu bộ thống kê và đầu nhận kênh giữa nhiều task async.
use std::sync::Arc;
// Nhập `Duration` và `Instant` để khai báo thời gian chờ và đo tổng thời gian chạy.
use std::time::{Duration, Instant};
// Nhập `mpsc` (Multi-Producer Single-Consumer) bất đồng bộ của Tokio cho hàng đợi có giới hạn sức chứa.
use tokio::sync::mpsc;

// =========================================================================
// KHỐI 1: ĐỊNH NGHĨA JOB & TRẠNG THÁI BACKPRESSURE
// =========================================================================
// Định nghĩa struct `Job` đại diện cho 1 tác vụ; `Debug` giúp in log, `Clone` cho phép sao chép dữ liệu job.
#[derive(Debug, Clone)]
// Khai báo các trường dữ liệu của một job trong hàng đợi.
struct Job {
    // Mã định danh duy nhất của job.
    id: u64,
    // Nội dung mô tả dữ liệu của job.
    payload: String,
    // Thời gian giả lập xử lý job (tính bằng mili-giây).
    work_ms: u64,
}

// Khai báo struct `QueueMetrics` chứa các bộ đếm nguyên tử phục vụ thống kê thời gian thực.
struct QueueMetrics {
    // Tổng số job đã được đẩy thành công vào hàng đợi.
    submitted: AtomicUsize,
    // Số lần Producer phải dừng chờ do kênh `mpsc` đang đầy (backpressure kích hoạt).
    backpressured_waits: AtomicUsize,
    // Tổng số job đã được các Worker xử lý xong.
    completed: AtomicUsize,
}

// =========================================================================
// KHỐI 2: PRODUCER (CÓ BACKPRESSURE) & WORKER POOL
// =========================================================================
// Hàm async tạo `total_jobs` job và đẩy vào kênh `tx` có cơ chế chống tràn RAM (backpressure).
async fn run_producer(
    // Đầu gửi `Sender<Job>` của kênh bounded `mpsc`.
    tx: mpsc::Sender<Job>,
    // Bộ đếm dùng chung bọc trong `Arc`.
    metrics: Arc<QueueMetrics>,
    // Tổng số job cần sinh ra.
    total_jobs: u64,
) {
    // Lặp mã job từ `1` đến `total_jobs` (bao gồm cả đầu cuối `..=`).
    for id in 1..=total_jobs {
        // Khởi tạo một `Job` mới; cứ mỗi job chia hết cho 4 thì gán thời gian xử lý nặng hơn (180ms vs 60ms).
        let job = Job {
            id,
            payload: format!("task_data_{}", id),
            work_ms: if id % 4 == 0 { 180 } else { 60 },
        };

        // Đặt trước 1 chỗ trống (`Permit`) trên kênh `mpsc`; nếu kênh đang đầy, `.await` sẽ nhường quyền điều khiển
        // cho runtime Tokio thay vì cấp phát vô hạn bộ nhớ trên heap.
        let permit = match tx.reserve().await {
            // Nhận được `permit` nghĩa là đã giữ chắc 1 slot trống trong hàng đợi.
            Ok(permit) => permit,
            // Trả về `Err` nếu toàn bộ đầu nhận (`Receiver`) đã bị đóng -> thoát vòng lặp.
            Err(_) => break,
        };

        // Kiểm tra dung lượng trống còn lại của kênh ngay thời điểm đặt chỗ.
        if tx.capacity() == 0 {
            // Tăng bộ đếm số lần bị backpressure (`Relaxed` vì chỉ dùng đếm thống kê) và lấy giá trị mới.
            let waits = metrics.backpressured_waits.fetch_add(1, Ordering::Relaxed) + 1;
            // In cảnh báo để quan sát thời điểm hàng đợi đầy và hãm tốc Producer.
            println!(
                "  [Backpressure] Queue day -> Producer tam dung o Job #{} (lan #{})",
                id, waits
            );
        }

        // Gửi `job` vào đúng slot đã giữ chỗ trước đó (không tốn thêm bước kiểm tra dung lượng).
        permit.send(job);
        // Ghi nhận đã nộp thêm 1 job thành công.
        metrics.submitted.fetch_add(1, Ordering::Relaxed);
    }
    // Thông báo khi Producer đã đẩy xong toàn bộ job và sắp thoát (đồng thời drop `tx` ở cuối hàm).
    println!("[Producer] Da day du {} job vao queue.", total_jobs);
}

// Hàm async đại diện cho 1 Worker liên tục kéo job từ hàng đợi và xử lý.
async fn run_worker(
    // Số thứ tự của Worker để in log dễ phân biệt.
    worker_id: usize,
    // Đầu nhận `Receiver<Job>` bọc trong `Arc<tokio::sync::Mutex<...>>` để nhiều Worker cùng nhận an toàn.
    rx: Arc<tokio::sync::Mutex<mpsc::Receiver<Job>>>,
    // Bộ đếm thống kê dùng chung.
    metrics: Arc<QueueMetrics>,
) {
    // Vòng lặp vô hạn cho tới khi kênh đóng và không còn job nào.
    loop {
        // Tạo block scope riêng để khóa `rx` chỉ trong lúc gọi `.recv().await` rồi tự nhả khóa ngay.
        let job = {
            // Khóa bất đồng bộ (`.await`) Mutex của đầu nhận `rx`.
            let mut guard = rx.lock().await;
            // Chờ nhận 1 job tiếp theo; trả về `Some(job)` hoặc `None` nếu kênh đã đóng và rỗng.
            guard.recv().await
        };

        // Xử lý kết quả nhận được từ kênh.
        match job {
            // Có job mới -> in log, ngủ giả lập xử lý, rồi tăng biến `completed`.
            Some(job) => {
                // In thông tin Worker, ID job, payload và thời gian xử lý.
                println!(
                    "  [Worker #{}] Bat dau Job #{} ({}) [{}ms]",
                    worker_id, job.id, job.payload, job.work_ms
                );
                // Giả lập công việc tốn thời gian bất đồng bộ (`work_ms` mili-giây).
                tokio::time::sleep(Duration::from_millis(job.work_ms)).await;
                // Tăng số job hoàn tất sau khi xử lý xong.
                metrics.completed.fetch_add(1, Ordering::Relaxed);
            }
            // Kênh đã đóng và hết sạch job -> in thông báo và `break` để kết thúc task Worker.
            None => {
                println!("[Worker #{}] Kenh da dong & het job -> dung.", worker_id);
                break;
            }
        }
    }
}

// =========================================================================
// KHỐI 3: MAIN — CHẠY THỬ BOUNDED QUEUE (CAPACITY = 8, 20 JOBS, 3 WORKERS)
// =========================================================================
// Macro của Tokio khởi tạo runtime đa luồng bất đồng bộ cho hàm `main`.
#[tokio::main]
// Hàm `main` bất đồng bộ, chạy trên Tokio runtime.
async fn main() {
    // Sức chứa tối đa của hàng đợi (chỉ giữ tối đa 8 job cùng lúc để kích hoạt backpressure).
    const QUEUE_CAPACITY: usize = 8;
    // Tổng số job Producer sẽ gửi vào hệ thống.
    const TOTAL_JOBS: u64 = 20;
    // Số lượng Worker chạy đồng thời để xử lý job.
    const NUM_WORKERS: usize = 3;

    // Ghi lại mốc thời gian bắt đầu để tính tổng thời gian thực thi.
    let start = Instant::now();
    // Tạo cặp `(Sender, Receiver)` có sức chứa giới hạn `QUEUE_CAPACITY`.
    let (tx, rx) = mpsc::channel::<Job>(QUEUE_CAPACITY);
    // Bọc `rx` trong `Arc<tokio::sync::Mutex<...>>` để chia sẻ cho tất cả `NUM_WORKERS` task.
    let rx = Arc::new(tokio::sync::Mutex::new(rx));

    // Khởi tạo toàn bộ bộ đếm thống kê ở giá trị `0` và bọc trong `Arc`.
    let metrics = Arc::new(QueueMetrics {
        submitted: AtomicUsize::new(0),
        backpressured_waits: AtomicUsize::new(0),
        completed: AtomicUsize::new(0),
    });

    // In cấu hình khởi chạy ban đầu.
    println!(
        "[forge-queue] Khoi tao Bounded Queue (cap={}) | {} Workers | {} Jobs\n",
        QUEUE_CAPACITY, NUM_WORKERS, TOTAL_JOBS
    );

    // Tạo vector chứa các `JoinHandle` của từng task Worker.
    let mut worker_handles = Vec::with_capacity(NUM_WORKERS);
    // Vòng lặp spawn `NUM_WORKERS` task bất đồng bộ trên Tokio runtime.
    for wid in 0..NUM_WORKERS {
        // Clone `Arc` trỏ tới `rx` cho Worker hiện tại.
        let rx_c = Arc::clone(&rx);
        // Clone `Arc` trỏ tới `metrics` cho Worker hiện tại.
        let m_c = Arc::clone(&metrics);
        // Spawn task `run_worker` và lưu handle vào vector.
        worker_handles.push(tokio::spawn(run_worker(wid, rx_c, m_c)));
    }

    // Spawn task Producer chạy song song với các Worker (`tx` được move vào `run_producer`).
    let prod_handle = tokio::spawn(run_producer(tx, Arc::clone(&metrics), TOTAL_JOBS));
    // Chờ Producer gửi xong toàn bộ job và tự drop `tx` (lúc này kênh mới có thể đóng khi hết job).
    prod_handle.await.unwrap();

    // Chờ tất cả Worker xử lý hết job còn lại trong hàng đợi và thoát sạch sẽ.
    for h in worker_handles {
        // Chờ từng `JoinHandle` hoàn tất và unwrap lỗi panic (nếu có).
        h.await.unwrap();
    }

    // In báo cáo tổng kết sau khi toàn bộ job đã hoàn tất.
    println!(
        "\n[forge-queue] Xong {} jobs trong {:.2}s | Submitted: {} | Completed: {} | Backpressure waits: {}",
        TOTAL_JOBS,
        start.elapsed().as_secs_f64(),
        metrics.submitted.load(Ordering::Relaxed),
        metrics.completed.load(Ordering::Relaxed),
        metrics.backpressured_waits.load(Ordering::Relaxed),
    );
}
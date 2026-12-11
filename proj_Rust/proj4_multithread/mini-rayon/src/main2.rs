// Sang Bước 2: Work-Stealing thực thụ với crossbeam-deque (Local LIFO Queue + Global Injector + Trộm task giữa các Worker).
// Ở Bước 1, tất cả Worker phải xếp hàng tranh nhau 1 khóa Mutex<Receiver> duy nhất — càng nhiều nhân CPU thì càng nghẽn khóa (lock contention). Ở Bước 2, ta loại bỏ hoàn toàn Mutex trên đường lấy việc bằng kiến trúc 3 tầng chuẩn rayon:
// Local Queue (Worker::new_lifo()): Mỗi thread sở hữu 1 hàng đợi riêng (không cần khóa khi tự pop()).
// Global Queue (Injector): Nơi luồng ngoài (main) đẩy việc vào. Khi 1 Worker lấy việc từ Injector, nó dùng steal_batch_and_pop để gom luôn 1 nửa số việc về Local Queue của mình.
// Work-Stealing (Stealer): Khi 1 Worker rảnh (Local rỗng và Global rỗng), nó đi vòng qua các Worker khác và trộm (steal) việc từ đầu kia của Local Queue (FIFO) để chạy tiếp.

use crossbeam_deque::{Injector, Steal, Stealer, Worker as LocalWorker};
use std::iter;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

type Job = Box<dyn FnOnce() + Send + 'static>;

// =========================================================================
// KHỐI 1: HÀM TÌM VIỆC 3 TẦNG (LOCAL -> GLOBAL -> STEAL)
// =========================================================================
fn find_task(
    worker_id: usize,
    local: &LocalWorker<Job>,
    global: &Injector<Job>,
    stealers: &[Stealer<Job>],
    steal_count: &AtomicUsize,
) -> Option<Job> {
    // Tầng 1: Ưu tiên lấy từ Local Queue của chính mình (LIFO - nóng L1/L2 Cache, không tranh chấp)
    local.pop().or_else(|| {
        // Lặp lại nếu gặp `Steal::Retry` (do có luồng khác đang thao tác song song trên cùng deque)
        iter::repeat_with(|| {
            // Tầng 2: Gom 1 lô (batch) từ Global Injector về Local Queue và lấy luôn 1 job ra chạy
            global.steal_batch_and_pop(local).or_else(|| {
                // Tầng 3: Global cũng rỗng -> đi trộm (steal) từ Local Queue của các Worker khác
                let stolen: Steal<Job> = stealers
                    .iter()
                    .enumerate()
                    .filter(|&(i, _)| i != worker_id) // Không tự trộm của chính mình
                    .map(|(_, s)| s.steal())
                    .collect(); // Gộp kết quả: có Success là trả ngay, có Retry thì thử lại

                if let Steal::Success(job) = stolen {
                    steal_count.fetch_add(1, Ordering::Relaxed); // Ghi nhận 1 pha trộm thành công
                    Steal::Success(job)
                } else {
                    stolen
                }
            })
        })
        .find(|s| !s.is_retry())
        .and_then(Steal::success)
    })
}

// =========================================================================
// KHỐI 2: WORK-STEALING THREAD POOL
// =========================================================================
pub struct ThreadPool {
    global: Arc<Injector<Job>>,    // Hàng đợi toàn cục lock-free
    shutdown: Arc<AtomicBool>,     // Cờ báo hiệu ngừng nhận việc mới
    steal_count: Arc<AtomicUsize>, // Thống kê tổng số lần các Worker trộm việc của nhau
    handles: Vec<thread::JoinHandle<()>>,
}

impl ThreadPool {
    pub fn new(size: usize) -> Self {
        assert!(size > 0, "So luong worker phai > 0");

        let global = Arc::new(Injector::<Job>::new());
        let shutdown = Arc::new(AtomicBool::new(false));
        let steal_count = Arc::new(AtomicUsize::new(0));

        // 1. Khởi tạo trước toàn bộ Local Queue cho từng Worker và trích xuất danh sách Stealer
        let mut local_queues = Vec::with_capacity(size);
        let mut stealers = Vec::with_capacity(size);
        for _ in 0..size {
            let w = LocalWorker::<Job>::new_lifo();
            stealers.push(w.stealer()); // Nhân bản đầu trộm (Stealer) cho các Worker khác dùng
            local_queues.push(w);
        }
        let stealers = Arc::new(stealers);

        // 2. Spawn N OS thread, mỗi thread giữ quyền sở hữu độc quyền 1 `local` queue
        let mut handles = Vec::with_capacity(size);
        for (id, local) in local_queues.into_iter().enumerate() {
            let global_c = Arc::clone(&global);
            let stealers_c = Arc::clone(&stealers);
            let shutdown_c = Arc::clone(&shutdown);
            let steal_c = Arc::clone(&steal_count);

            let handle = thread::spawn(move || loop {
                if let Some(job) = find_task(id, &local, &global_c, &stealers_c, &steal_c) {
                    job();
                } else if shutdown_c.load(Ordering::Acquire) {
                    // Chỉ thoát khi đã có lệnh shutdown VÀ cả 3 tầng hàng đợi đều đã sạch việc
                    println!(
                        "[Worker #{}] Het viec & nhan lenh shutdown -> tat luong.",
                        id
                    );
                    break;
                } else {
                    // Tạm nhường CPU khi chưa có việc (Bước 3 sẽ thay bằng Condvar để CPU về 0%)
                    thread::yield_now();
                }
            });
            handles.push(handle);
        }

        ThreadPool {
            global,
            shutdown,
            steal_count,
            handles,
        }
    }

    // Đẩy 1 job vào Global Injector (lock-free, không cần Mutex)
    pub fn execute<F>(&self, f: F)
    where
        F: FnOnce() + Send + 'static,
    {
        self.global.push(Box::new(f));
    }
}

impl Drop for ThreadPool {
    fn drop(&mut self) {
        // 1. Bật cờ shutdown (Release để đảm bảo mọi push trước đó đều hiển thị với các Worker)
        self.shutdown.store(true, Ordering::Release);

        // 2. Chờ tất cả Worker chạy nốt việc còn tồn rồi mới thoát
        for handle in self.handles.drain(..) {
            handle.join().expect("Worker bi panic");
        }
        println!(
            "[Stats] Tong so lan Work-Stealing (trom task giua cac Worker): {}",
            self.steal_count.load(Ordering::Relaxed)
        );
    }
}

// =========================================================================
// KHỐI 3: MAIN — TEST WORK-STEALING VỚI 24 TASK KHÔNG ĐỀU NHAU
// =========================================================================
fn main() {
    let num_threads = 4;
    let start = Instant::now();

    println!(
        "[mini-rayon] Khoi tao Work-Stealing Pool ({} threads)...\n",
        num_threads
    );

    {
        let pool = ThreadPool::new(num_threads);

        // Đẩy dồn 24 task có độ nặng khác nhau (task chia hết cho 3 nặng 120ms, còn lại 20ms)
        // để kích thích các Worker làm xong sớm tự đi trộm việc từ Worker đang ôm nhiều việc
        for task_id in 0..24 {
            pool.execute(move || {
                let work_ms = if task_id % 3 == 0 { 120 } else { 20 };
                let tid = thread::current().id();
                println!(
                    "  -> Task #{:<2} ({:>3}ms) chay tren {:?}",
                    task_id, work_ms, tid
                );
                thread::sleep(Duration::from_millis(work_ms));
            });
        }
    } // <-- Drop() tại đây sẽ chờ chạy xong toàn bộ 24 task và in số lần trộm task

    println!(
        "\n[mini-rayon] Hoan tat 24 task trong {:.2}s!",
        start.elapsed().as_secs_f64()
    );
}

// 1. Sửa lỗi biên dịch (chỉ thiếu 1 lệnh)
// Cả 3 lỗi đều bắt nguồn từ việc chưa thêm crossbeam-deque vào Cargo.toml (2 lỗi E0282 là lỗi kéo theo vì Rust chưa biết kiểu Stealer và Steal).

// Chạy lệnh này ngay trong thư mục mini-rayon rồi chạy lại:

// PowerShell

// cargo add crossbeam-deque
// cargo run

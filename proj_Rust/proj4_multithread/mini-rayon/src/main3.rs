// 24 task chạy xong trong 0.35s với 7 pha Work-Stealing là bộ chia việc đã cân bằng tải rất tốt.

// Sang Bước 3: Parking / Unparking với Condvar (Ngủ về 0% CPU khi rảnh).

// Ở Bước 2, khi hết việc, các Worker gọi thread::yield_now() liên tục — nếu giữ Pool sống lâu để chờ request (như web server), CPU sẽ bị đốt 100% vô ích. Ở Bước 3, ta dùng Mutex<()> + Condvar theo cơ chế 2 pha chuẩn hệ thống:

// Chống mất tín hiệu đánh thức (Lost Wakeup): Trước khi đi ngủ (cvar.wait), Worker phải giữ park_lock và kiểm tra lại lần cuối xem global có thật sự rỗng và chưa shutdown không. Phía execute() sau khi push cũng khóa nhẹ park_lock rồi mới gọi notify_one().

// Đếm số lần ngủ (sleep_count): Ghi nhận số lần Worker đi ngủ để kiểm chứng khi Pool rảnh giữa 2 đợt việc.
use crossbeam_deque::{Injector, Steal, Stealer, Worker as LocalWorker};
use std::iter;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex}; // [MỚI] Condvar + Mutex dùng để cho Worker ngủ (park) và đánh thức (unpark)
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
    local.pop().or_else(|| {
        iter::repeat_with(|| {
            global.steal_batch_and_pop(local).or_else(|| {
                let stolen: Steal<Job> = stealers
                    .iter()
                    .enumerate()
                    .filter(|&(i, _)| i != worker_id)
                    .map(|(_, s)| s.steal())
                    .collect();

                if let Steal::Success(job) = stolen {
                    steal_count.fetch_add(1, Ordering::Relaxed);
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
// KHỐI 2 [CẬP NHẬT]: WORK-STEALING POOL + CONDVAR PARKING (0% CPU KHI RẢNH)
// =========================================================================
struct SharedState {
    global: Injector<Job>,
    shutdown: AtomicBool,
    steal_count: AtomicUsize,
    sleep_count: AtomicUsize, // [MỚI] Đếm tổng số lần Worker vào trạng thái ngủ sâu
    park_lock: Mutex<()>, // [MỚI] Khóa đồng bộ điều kiện ngủ/thức (không khóa khi đang lấy việc)
    park_cvar: Condvar,   // [MỚI] Biến điều kiện để OS đưa thread về 0% CPU và đánh thức tức thì
}

pub struct ThreadPool {
    shared: Arc<SharedState>,
    handles: Vec<thread::JoinHandle<()>>,
}

impl ThreadPool {
    pub fn new(size: usize) -> Self {
        assert!(size > 0, "So luong worker phai > 0");

        let shared = Arc::new(SharedState {
            global: Injector::new(),
            shutdown: AtomicBool::new(false),
            steal_count: AtomicUsize::new(0),
            sleep_count: AtomicUsize::new(0),
            park_lock: Mutex::new(()),
            park_cvar: Condvar::new(),
        });

        let mut local_queues = Vec::with_capacity(size);
        let mut stealers = Vec::with_capacity(size);
        for _ in 0..size {
            let w = LocalWorker::<Job>::new_lifo();
            stealers.push(w.stealer());
            local_queues.push(w);
        }
        let stealers = Arc::new(stealers);

        let mut handles = Vec::with_capacity(size);
        for (id, local) in local_queues.into_iter().enumerate() {
            let shared_c = Arc::clone(&shared);
            let stealers_c = Arc::clone(&stealers);

            let handle = thread::spawn(move || loop {
                if let Some(job) = find_task(
                    id,
                    &local,
                    &shared_c.global,
                    &stealers_c,
                    &shared_c.steal_count,
                ) {
                    job();
                    continue;
                }

                // [MỚI] Hết việc -> Khóa `park_lock` để kiểm tra lại lần cuối trước khi ngủ
                let guard = shared_c.park_lock.lock().unwrap();

                // Nếu vừa có việc mới đẩy vào Global trong tích tắc vừa rồi -> không ngủ, quay lại làm ngay
                if !shared_c.global.is_empty() {
                    continue;
                }

                // Nếu đã có lệnh shutdown và Global đã rỗng -> thoát luồng sạch sẽ
                if shared_c.shutdown.load(Ordering::Acquire) {
                    println!(
                        "[Worker #{}] Het viec & nhan lenh shutdown -> tat luong.",
                        id
                    );
                    break;
                }

                // [MỚI] Nhả khóa và ngủ sâu (0% CPU) cho tới khi có `notify_one()` hoặc `notify_all()`
                shared_c.sleep_count.fetch_add(1, Ordering::Relaxed);
                let _guard = shared_c.park_cvar.wait(guard).unwrap();
            });
            handles.push(handle);
        }

        ThreadPool { shared, handles }
    }

    pub fn execute<F>(&self, f: F)
    where
        F: FnOnce() + Send + 'static,
    {
        self.shared.global.push(Box::new(f));

        // [MỚI] Khóa nhẹ `park_lock` trước khi gọi `notify_one()` để chống Lost Wakeup
        let _guard = self.shared.park_lock.lock().unwrap();
        self.shared.park_cvar.notify_one();
    }
}

impl Drop for ThreadPool {
    fn drop(&mut self) {
        self.shared.shutdown.store(true, Ordering::Release);

        // [MỚI] Đánh thức TẤT CẢ Worker đang ngủ để chúng kiểm tra cờ `shutdown` và thoát
        {
            let _guard = self.shared.park_lock.lock().unwrap();
            self.shared.park_cvar.notify_all();
        }

        for handle in self.handles.drain(..) {
            handle.join().expect("Worker bi panic");
        }
        println!(
            "[Stats] Work-Stealing: {} lan | Condvar Sleep (0% CPU): {} lan",
            self.shared.steal_count.load(Ordering::Relaxed),
            self.shared.sleep_count.load(Ordering::Relaxed)
        );
    }
}

// =========================================================================
// KHỐI 3: MAIN — TEST 2 ĐỢT VIỆC CÁCH NHAU 1 GIÂY (KIỂM CHỨNG NGỦ & THỨC)
// =========================================================================
fn main() {
    let num_threads = 4;
    let start = Instant::now();

    println!(
        "[mini-rayon] Khoi tao Work-Stealing + Condvar Pool ({} threads)...\n",
        num_threads
    );

    {
        let pool = ThreadPool::new(num_threads);

        // Đợt 1: Đẩy 8 task
        println!("--- Dot 1: Day 8 task ---");
        for task_id in 0..8 {
            pool.execute(move || {
                println!(
                    "  -> [Dot 1] Task #{} tren {:?}",
                    task_id,
                    thread::current().id()
                );
                thread::sleep(Duration::from_millis(50));
            });
        }

        // Nghỉ 1 giây: lúc này cả 4 Worker làm xong Đợt 1 sẽ tự đi ngủ về 0% CPU
        thread::sleep(Duration::from_secs(1));
        println!("\n--- Sau 1s nghi (cac Worker dang ngu 0% CPU), day tiep Dot 2 ---");

        // Đợt 2: Đẩy thêm 8 task -> Condvar lập tức đánh thức các Worker dậy chạy tiếp
        for task_id in 8..16 {
            pool.execute(move || {
                println!(
                    "  -> [Dot 2] Task #{} tren {:?}",
                    task_id,
                    thread::current().id()
                );
                thread::sleep(Duration::from_millis(50));
            });
        }
    }

    println!(
        "\n[mini-rayon] Hoan tat 2 dot (16 task + 1s idle) trong {:.2}s!",
        start.elapsed().as_secs_f64()
    );
}

// Chạy thử Bước 3:
// PowerShell

// cargo run
// Bạn sẽ thấy Đợt 1 chạy xong, Pool nghỉ 1 giây (cả 4 Worker tự ngủ về 0% CPU), rồi Đợt 2 đẩy vào là các Worker lập tức thức dậy xử lý tiếp, và cuối log in ra số lần Condvar Sleep (0% CPU).

// Sang Bước 4 (Bước cuối của mini-rayon): Xây dựng hàm par_map song song & Benchmark vắt kiệt CPU (1 luồng vs Đa luồng).

// Điểm hay của Benchmark này:
// Ta dùng bài toán đếm số nguyên tố từ 2 đến 1.000.000 chia thành từng lô 5.000 số:

// Các lô đầu (số nhỏ) chạy cực nhanh, các lô cuối (số gần 1.000.000) tốn CPU gấp hàng chục lần.

// Đây là kịch bản hoàn hảo để Work-Stealing tự động cân bằng tải giữa các nhân CPU, đồng thời hàm par_map vẫn giữ nguyên đúng thứ tự kết quả đầu ra nhờ gán chunk_idx và gom qua mpsc::channel.

use crossbeam_deque::{Injector, Steal, Stealer, Worker as LocalWorker};
use std::iter;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::thread;
use std::time::Instant;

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
// KHỐI 2: WORK-STEALING THREAD POOL + CONDVAR PARKING
// =========================================================================
struct SharedState {
    global: Injector<Job>,
    shutdown: AtomicBool,
    steal_count: AtomicUsize,
    sleep_count: AtomicUsize,
    park_lock: Mutex<()>,
    park_cvar: Condvar,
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

                let guard = shared_c.park_lock.lock().unwrap();
                if !shared_c.global.is_empty() {
                    continue;
                }
                if shared_c.shutdown.load(Ordering::Acquire) {
                    break;
                }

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
        let _guard = self.shared.park_lock.lock().unwrap();
        self.shared.park_cvar.notify_one();
    }

    // =========================================================================
    // HÀM `par_map`: CHIA MẢNG O(N) BẰNG ITERATOR, XỬ LÝ SONG SONG & GIỮ ĐÚNG THỨ TỰ
    // =========================================================================
    pub fn par_map<T, R, F>(&self, items: Vec<T>, chunk_size: usize, f: F) -> Vec<R>
    where
        T: Send + 'static,
        R: Send + 'static,
        F: Fn(T) -> R + Send + Sync + 'static,
    {
        if items.is_empty() {
            return Vec::new();
        }
        let chunk_size = chunk_size.max(1);
        let f = Arc::new(f);
        let (tx, rx) = mpsc::channel::<(usize, Vec<R>)>();

        // 1. Cắt `items` thành từng lô O(N) bằng iterator (KHÔNG dịch chuyển bộ nhớ như `drain(..take)`)
        let mut iter = items.into_iter();
        let mut num_chunks = 0usize;
        loop {
            let chunk: Vec<T> = iter.by_ref().take(chunk_size).collect();
            if chunk.is_empty() {
                break;
            }
            let chunk_idx = num_chunks;
            num_chunks += 1;

            let f_c = Arc::clone(&f);
            let tx_c = tx.clone();

            self.execute(move || {
                let mapped: Vec<R> = chunk.into_iter().map(|x| f_c(x)).collect();
                let _ = tx_c.send((chunk_idx, mapped));
            });
        }
        drop(tx);

        // 2. Thu gom kết quả từ mọi Worker và sắp xếp lại đúng thứ tự `chunk_idx`
        let mut results: Vec<(usize, Vec<R>)> = Vec::with_capacity(num_chunks);
        for _ in 0..num_chunks {
            if let Ok(part) = rx.recv() {
                results.push(part);
            }
        }
        results.sort_unstable_by_key(|&(idx, _)| idx);

        // 3. Nối các lô đã sắp xếp thành 1 Vec<R> duy nhất
        results.into_iter().flat_map(|(_, v)| v).collect()
    }
}

impl Drop for ThreadPool {
    fn drop(&mut self) {
        self.shared.shutdown.store(true, Ordering::Release);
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
// KHỐI 3: BENCHMARK ĐẾM SỐ NGUYÊN TỐ (1 LUỒNG VS `mini-rayon` ĐA LUỒNG)
// =========================================================================
fn is_prime(n: u64) -> bool {
    if n < 2 {
        return false;
    }
    if n == 2 || n == 3 {
        return true;
    }
    if n % 2 == 0 || n % 3 == 0 {
        return false;
    }
    let mut i = 5;
    while i * i <= n {
        if n % i == 0 || n % (i + 2) == 0 {
            return false;
        }
        i += 6;
    }
    true
}

fn main() {
    let limit: u64 = 1_000_000;
    let num_cores = thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4);

    println!(
        "[mini-rayon] Benchmark kiem tra so nguyen to tu 2..={} (CPU: {} logical cores)\n",
        limit, num_cores
    );

    // 1. Chạy tuần tự 1 luồng
    let data_single: Vec<u64> = (2..=limit).collect();
    let t1 = Instant::now();
    let single_count = data_single.into_iter().filter(|&n| is_prime(n)).count();
    let single_secs = t1.elapsed().as_secs_f64();
    println!(
        "  [1 luong]       Tim thay {} so nguyen to trong {:.4}s",
        single_count, single_secs
    );

    // 2. Chạy song song bằng `mini-rayon`
    let data_par: Vec<u64> = (2..=limit).collect();
    let par_secs;
    let par_count;
    {
        let pool = ThreadPool::new(num_cores);
        let t2 = Instant::now();
        let flags = pool.par_map(data_par, 5_000, is_prime);
        par_count = flags.into_iter().filter(|&ok| ok).count();
        par_secs = t2.elapsed().as_secs_f64();
        println!(
            "  [mini-rayon {}x] Tim thay {} so nguyen to trong {:.4}s",
            num_cores, par_count, par_secs
        );
    }

    assert_eq!(
        single_count, par_count,
        "Ket qua 1 luong va da luong phai khop 100%!"
    );
    println!(
        "\n=> Tang toc (Speedup): {:.2}x nhanh hon 1 luong!",
        single_secs / par_secs
    );
}

// Chạy Benchmark Bước 4 (nhớ thêm --release để bật tối ưu CPU):
// PowerShell

// cargo run --release
// Bạn sẽ thấy kết quả khớp đúng 78.498 số nguyên tố ở cả 2 chế độ, kèm hệ số Speedup (thường đạt 4x–8x tùy số nhân vật lý của CPU) và số lần Work-Stealing.

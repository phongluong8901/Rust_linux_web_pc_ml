// Bước 1: Fixed Thread Pool & Graceful Drop (src/main.rs)

use std::sync::{mpsc, Arc, Mutex}; // mpsc: kênh gửi việc; Arc: chia sẻ đa luồng; Mutex: khóa đọc đầu nhận
use std::thread; // Tạo và quản lý các OS thread thật
use std::time::{Duration, Instant};

// =========================================================================
// KHỐI 1: ĐỊNH NGHĨA KIỂU JOB & CẤU TRÚC WORKER
// =========================================================================

// Một Job là bất kỳ closure nào chạy 1 lần (FnOnce), gửi được sang luồng khác (Send),
// và không giữ tham chiếu tạm thời ('static). Bọc trong Box để có kích thước cố định.
type Job = Box<dyn FnOnce() + Send + 'static>;

struct Worker {
    id: usize,
    // Bọc JoinHandle trong Option để có thể `.take()` quyền sở hữu khi gọi `.join()` trong Drop
    handle: Option<thread::JoinHandle<()>>,
}

impl Worker {
    fn new(id: usize, receiver: Arc<Mutex<mpsc::Receiver<Job>>>) -> Self {
        let handle = thread::spawn(move || loop {
            // 1. Khóa Mutex để lấy 1 job ra khỏi kênh, rồi THẢ KHÓA NGAY LẬP TỨC sau dấu chấm phẩy!
            // (Rất quan trọng: nếu giữ khóa trong lúc chạy `job()`, các thread khác sẽ bị chặn hết -> mất đa luồng)
            let message = receiver.lock().unwrap().recv();

            match message {
                Ok(job) => {
                    // 2. Thực thi job song song (lúc này Mutex đã được mở cho thread khác lấy việc)
                    job();
                }
                Err(_) => {
                    // 3. Đầu gửi (Sender) đã bị drop -> không còn việc mới -> thoát vòng lặp sạch sẽ
                    println!("[Worker #{}] Nhan tin hieu dong kenh -> tat luong.", id);
                    break;
                }
            }
        });

        Worker {
            id,
            handle: Some(handle),
        }
    }
}

// =========================================================================
// KHỐI 2: CẤU TRÚC THREAD POOL & CƠ CHẾ GRACEFUL SHUTDOWN (DROP)
// =========================================================================
pub struct ThreadPool {
    workers: Vec<Worker>,
    // Bọc Sender trong Option để chủ động `.take()` và `drop()` nó trước khi chờ các worker join
    sender: Option<mpsc::Sender<Job>>,
}

impl ThreadPool {
    pub fn new(size: usize) -> Self {
        assert!(size > 0, "So luong worker phai > 0");

        let (sender, receiver) = mpsc::channel::<Job>();
        // Bọc Receiver trong Arc<Mutex<...>> để nhiều Worker cùng chia sẻ 1 đầu nhận
        let receiver = Arc::new(Mutex::new(receiver));

        let mut workers = Vec::with_capacity(size);
        for id in 0..size {
            workers.push(Worker::new(id, Arc::clone(&receiver)));
        }

        ThreadPool {
            workers,
            sender: Some(sender),
        }
    }

    // Đẩy 1 tác vụ bất kỳ vào hàng đợi của Pool
    pub fn execute<F>(&self, f: F)
    where
        F: FnOnce() + Send + 'static,
    {
        let job = Box::new(f);
        if let Some(ref sender) = self.sender {
            sender
                .send(job)
                .expect("Khong the gui job: ThreadPool da dong");
        }
    }
}

// Tự động chạy khi biến `pool` ra khỏi phạm vi (scope)
impl Drop for ThreadPool {
    fn drop(&mut self) {
        // 1. Hủy Sender trước -> mọi Worker đang chờ ở `.recv()` sẽ nhận `Err` và tự thoát vòng lặp
        drop(self.sender.take());

        // 2. Chờ từng Worker chạy nốt job cuối cùng rồi mới kết thúc chương trình
        for worker in &mut self.workers {
            if let Some(handle) = worker.handle.take() {
                handle.join().expect("Worker bi panic khi dang chay");
            }
            let _ = worker.id;
        }
    }
}

// =========================================================================
// KHỐI 3: MAIN — CHẠY THỬ 12 TASK TRÊN POOL 4 LUỒNG
// =========================================================================
fn main() {
    let num_threads = 4;
    let start = Instant::now();

    println!(
        "[mini-rayon] Khoi tao Fixed Thread Pool voi {} OS threads...\n",
        num_threads
    );

    {
        let pool = ThreadPool::new(num_threads);

        for task_id in 0..12 {
            pool.execute(move || {
                let tid = thread::current().id();
                println!("  -> Task #{:<2} dang chay tren {:?}", task_id, tid);
                // Giả lập công việc tốn 150ms CPU/IO
                thread::sleep(Duration::from_millis(150));
            });
        }

        println!("\n[Main] Da day xong 12 task vao Pool. Dang cho Drop() thu hoi cac luong...\n");
    } // <-- `pool` bị Drop tại đây: tự động chờ chạy xong hết 12 task rồi mới xuống dòng dưới

    println!(
        "\n[mini-rayon] Hoan tat toan bo 12 task trong {:.2}s (neu chay 1 luong se mat ~1.80s)!",
        start.elapsed().as_secs_f64()
    );
}

// Chạy thử Bước 1:
// PowerShell

// cargo run
// Kết quả đạt chuẩn:

// 12 task chạy song song trên 4 ThreadId khác nhau.

// Tổng thời gian chỉ mất khoảng ~0.46s thay vì 1.80s (tăng tốc ~4x).

// Cuối log thấy cả 4 [Worker #0..3] in thông báo nhận tín hiệu đóng kênh và tắt sạch sẽ trước khi [Main] kết thúc.

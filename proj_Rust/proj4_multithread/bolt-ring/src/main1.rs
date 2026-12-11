// Bước 1: SPSC Lock-Free Ring Buffer (src/main.rs)

use std::cell::UnsafeCell;
use std::mem::MaybeUninit;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Instant;

// =========================================================================
// KHỐI 1: CẤU TRÚC SPSC LOCK-FREE RING BUFFER (CHƯA CHỐNG FALSE SHARING)
// =========================================================================
pub struct SpscRingBuffer<T> {
    buffer: Box<[UnsafeCell<MaybeUninit<T>>]>, // Mảng cố định trên Heap
    mask: usize,                               // = capacity - 1 (dùng cho phép `& mask` thay `%`)
    head: AtomicUsize,                         // Chỉ số đọc (chỉ Consumer tăng, Producer chỉ đọc)
    tail: AtomicUsize,                         // Chỉ số ghi (chỉ Producer tăng, Consumer chỉ đọc)
}

// Cam kết với Rust: SpscRingBuffer an toàn để chia sẻ giữa 2 luồng nếu T: Send
// (vì Producer chỉ ghi vào slot `tail`, Consumer chỉ đọc từ slot `head`, không bao giờ đụng nhau)
unsafe impl<T: Send> Sync for SpscRingBuffer<T> {}
unsafe impl<T: Send> Send for SpscRingBuffer<T> {}

impl<T> SpscRingBuffer<T> {
    pub fn new(capacity: usize) -> Self {
        assert!(
            capacity >= 2 && capacity.is_power_of_two(),
            "Capacity bat buoc phai la luy thua cua 2 (vd: 1024, 65536)"
        );

        let mut vec = Vec::with_capacity(capacity);
        for _ in 0..capacity {
            vec.push(UnsafeCell::new(MaybeUninit::uninit()));
        }

        Self {
            buffer: vec.into_boxed_slice(),
            mask: capacity - 1,
            head: AtomicUsize::new(0),
            tail: AtomicUsize::new(0),
        }
    }

    // Producer gọi: Đẩy 1 phần tử vào cuối vòng. Trả về Err(val) nếu buffer đang đầy.
    #[inline]
    pub fn try_push(&self, val: T) -> Result<(), T> {
        // Chỉ Producer sửa `tail` nên tự đọc bằng `Relaxed` là đủ
        let tail = self.tail.load(Ordering::Relaxed);
        // Đọc `head` của Consumer bằng `Acquire` để chắc chắn Consumer đã đọc xong slot cũ
        let head = self.head.load(Ordering::Acquire);

        // Dùng phép trừ wrapping để tránh tràn số khi chạy hàng tỷ sự kiện
        if tail.wrapping_sub(head) == self.buffer.len() {
            return Err(val); // Buffer đầy
        }

        let idx = tail & self.mask; // Nhanh hơn `tail % capacity` nhiều lần
        unsafe {
            (*self.buffer[idx].get()).write(val);
        }

        // Công bố `tail + 1` bằng `Release`: đảm bảo lệnh `.write(val)` ở trên
        // đã hoàn tất vào RAM/Cache trước khi Consumer nhìn thấy `tail` mới
        self.tail.store(tail.wrapping_add(1), Ordering::Release);
        Ok(())
    }

    // Consumer gọi: Lấy 1 phần tử ở đầu vòng. Trả về None nếu buffer đang rỗng.
    #[inline]
    pub fn try_pop(&self) -> Option<T> {
        // Chỉ Consumer sửa `head` nên tự đọc bằng `Relaxed`
        let head = self.head.load(Ordering::Relaxed);
        // Đọc `tail` của Producer bằng `Acquire` để thấy trọn vẹn dữ liệu Producer vừa ghi
        let tail = self.tail.load(Ordering::Acquire);

        if head == tail {
            return None; // Buffer rỗng
        }

        let idx = head & self.mask;
        let val = unsafe { (*self.buffer[idx].get()).assume_init_read() };

        // Công bố `head + 1` bằng `Release` để Producer biết slot này đã trống
        self.head.store(head.wrapping_add(1), Ordering::Release);
        Some(val)
    }
}

// Dọn dẹp các phần tử còn sót lại trong buffer nếu bị Drop khi chưa đọc hết
impl<T> Drop for SpscRingBuffer<T> {
    fn drop(&mut self) {
        let mut head = *self.head.get_mut();
        let tail = *self.tail.get_mut();
        while head != tail {
            let idx = head & self.mask;
            unsafe {
                (*self.buffer[idx].get()).assume_init_drop();
            }
            head = head.wrapping_add(1);
        }
    }
}

// =========================================================================
// KHỐI 2: BENCHMARK 10 TRIỆU SỰ KIỆN (0 MUTEX)
// =========================================================================
fn main() {
    const CAPACITY: usize = 1 << 16; // 65,536 slots
    const TOTAL_EVENTS: u64 = 10_000_000; // 10 triệu sự kiện

    let ring = Arc::new(SpscRingBuffer::<u64>::new(CAPACITY));
    let ring_prod = Arc::clone(&ring);
    let ring_cons = Arc::clone(&ring);

    println!(
        "[bolt-ring] Benchmark SPSC Lock-Free ({} slots, {} events)...",
        CAPACITY, TOTAL_EVENTS
    );

    let start = Instant::now();

    // Luồng Producer: bắn liên tục 10 triệu số từ 0..TOTAL_EVENTS
    let producer = thread::spawn(move || {
        for i in 0..TOTAL_EVENTS {
            let mut val = i;
            while let Err(v) = ring_prod.try_push(val) {
                val = v;
                std::hint::spin_loop(); // Báo CPU đang spin chờ slot trống
            }
        }
    });

    // Luồng Consumer: đọc đủ 10 triệu số và kiểm tra đúng thứ tự + tổng checksum
    let consumer = thread::spawn(move || {
        let mut sum: u64 = 0;
        for expected in 0..TOTAL_EVENTS {
            loop {
                if let Some(v) = ring_cons.try_pop() {
                    debug_assert_eq!(v, expected);
                    sum = sum.wrapping_add(v);
                    break;
                }
                std::hint::spin_loop();
            }
        }
        sum
    });

    producer.join().unwrap();
    let checksum = consumer.join().unwrap();
    let elapsed = start.elapsed().as_secs_f64();
    let throughput = (TOTAL_EVENTS as f64 / elapsed) / 1_000_000.0;

    let expected_sum = (TOTAL_EVENTS - 1) * TOTAL_EVENTS / 2;
    assert_eq!(checksum, expected_sum, "Sai lech du lieu!");

    println!(
        "[bolt-ring] Hoan tat 10,000,000 events trong {:.4}s | Thong luong: {:.2} trieu ops/sec!",
        elapsed, throughput
    );
}

// Chạy thử Bước 1 (bắt buộc chạy --release để đo đúng tốc độ Lock-Free):
// PowerShell

// cargo run --release

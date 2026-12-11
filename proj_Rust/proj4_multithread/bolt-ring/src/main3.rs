// 206.26 triệu ops/sec (10 triệu sự kiện chỉ trong 0.0485 giây) — con số đúng chuẩn lock-free SPSC không Mutex khi chống False Sharing trên cache line 64 bytes.Sang Bước 3 của bolt-ring: Batching (đẩy/kéo theo lô) & Adaptive Backoff (spin_loop $\rightarrow$ yield_now).

// Vì sao cần thêm 2 kỹ thuật này ở Bước 3?
// Batching (push_batch / pop_batch): Thay vì cập nhật con trỏ atomic tail.store(..., Release) sau từng phần tử một, ta ghi liên tiếp
// 𝐾
// K phần tử vào vòng rồi mới đẩy tail 1 lần duy nhất (Release 1 lần cho cả lô)
// →
// → giảm số lần đồng bộ bộ nhớ giữa 2 nhân CPU.

// Adaptive Backoff: Khi buffer tạm đầy hoặc rỗng, quay spin_loop() vài chục nhịp đầu để giữ độ trễ cực thấp (tránh context switch tốn kém), nếu vẫn chưa có slot/dữ liệu thì chuyển sang thread::yield_now() để nhường CPU cho các luồng khác.
use std::cell::{Cell, UnsafeCell};
use std::mem::MaybeUninit;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Instant;

// =========================================================================
// KHỐI 1: CACHE-ALIGNED ATOMIC (64 BYTES) & BACKOFF THÍCH ỨNG
// =========================================================================
#[repr(align(64))]
struct CacheAlignedAtomicUsize(AtomicUsize);

impl CacheAlignedAtomicUsize {
    fn new(v: usize) -> Self {
        Self(AtomicUsize::new(v))
    }

    #[inline]
    fn load(&self, order: Ordering) -> usize {
        self.0.load(order)
    }

    #[inline]
    fn store(&self, val: usize, order: Ordering) {
        self.0.store(val, order);
    }

    #[inline]
    fn get_mut(&mut self) -> &mut usize {
        self.0.get_mut()
    }
}

// [MỚI] Bộ nhường CPU theo bậc: quay spin 32 lần đầu cho độ trễ thấp, sau đó `yield_now()`
struct Backoff {
    spins: u32,
}

impl Backoff {
    fn new() -> Self {
        Self { spins: 0 }
    }

    #[inline]
    fn snooze(&mut self) {
        if self.spins < 32 {
            for _ in 0..(1 << self.spins.min(6)) {
                std::hint::spin_loop();
            }
            self.spins += 1;
        } else {
            thread::yield_now();
        }
    }

    #[inline]
    fn reset(&mut self) {
        self.spins = 0;
    }
}

// =========================================================================
// KHỐI 2 [CẬP NHẬT]: SPSC RING BUFFER + BATCH PUSH/POP
// =========================================================================
pub struct SpscRingBuffer<T> {
    buffer: Box<[UnsafeCell<MaybeUninit<T>>]>,
    mask: usize,
    head: CacheAlignedAtomicUsize,
    tail: CacheAlignedAtomicUsize,
    cached_head: Cell<usize>,
    cached_tail: Cell<usize>,
}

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
            head: CacheAlignedAtomicUsize::new(0),
            tail: CacheAlignedAtomicUsize::new(0),
            cached_head: Cell::new(0),
            cached_tail: Cell::new(0),
        }
    }

    #[inline]
    pub fn try_push(&self, val: T) -> Result<(), T> {
        let tail = self.tail.load(Ordering::Relaxed);
        let cap = self.buffer.len();

        let mut head = self.cached_head.get();
        if tail.wrapping_sub(head) == cap {
            head = self.head.load(Ordering::Acquire);
            self.cached_head.set(head);
            if tail.wrapping_sub(head) == cap {
                return Err(val);
            }
        }

        let idx = tail & self.mask;
        unsafe {
            (*self.buffer[idx].get()).write(val);
        }

        self.tail.store(tail.wrapping_add(1), Ordering::Release);
        Ok(())
    }

    // [MỚI] Đẩy tối đa 1 lô phần tử từ slice `items`, chỉ cập nhật atomic `tail` 1 lần sau khi ghi xong cả lô
    pub fn push_batch(&self, items: &[T]) -> usize
    where
        T: Copy,
    {
        if items.is_empty() {
            return 0;
        }

        let tail = self.tail.load(Ordering::Relaxed);
        let cap = self.buffer.len();

        let mut head = self.cached_head.get();
        let mut avail = cap - tail.wrapping_sub(head);
        if avail == 0 {
            head = self.head.load(Ordering::Acquire);
            self.cached_head.set(head);
            avail = cap - tail.wrapping_sub(head);
            if avail == 0 {
                return 0;
            }
        }

        let n = items.len().min(avail);
        for (i, &item) in items[..n].iter().enumerate() {
            let idx = tail.wrapping_add(i) & self.mask;
            unsafe {
                (*self.buffer[idx].get()).write(item);
            }
        }

        // Công bố toàn bộ `n` phần tử mới trong 1 lệnh `Release` duy nhất
        self.tail.store(tail.wrapping_add(n), Ordering::Release);
        n
    }

    #[inline]
    pub fn try_pop(&self) -> Option<T> {
        let head = self.head.load(Ordering::Relaxed);

        let mut tail = self.cached_tail.get();
        if head == tail {
            tail = self.tail.load(Ordering::Acquire);
            self.cached_tail.set(tail);
            if head == tail {
                return None;
            }
        }

        let idx = head & self.mask;
        let val = unsafe { (*self.buffer[idx].get()).assume_init_read() };

        self.head.store(head.wrapping_add(1), Ordering::Release);
        Some(val)
    }

    // [MỚI] Kéo tối đa `max_items` phần tử vào `out`, chỉ cập nhật atomic `head` 1 lần cho cả lô
    pub fn pop_batch(&self, out: &mut Vec<T>, max_items: usize) -> usize {
        if max_items == 0 {
            return 0;
        }

        let head = self.head.load(Ordering::Relaxed);
        let mut tail = self.cached_tail.get();
        let mut avail = tail.wrapping_sub(head);
        if avail == 0 {
            tail = self.tail.load(Ordering::Acquire);
            self.cached_tail.set(tail);
            avail = tail.wrapping_sub(head);
            if avail == 0 {
                return 0;
            }
        }

        let n = max_items.min(avail);
        out.reserve(n);
        for i in 0..n {
            let idx = head.wrapping_add(i) & self.mask;
            let val = unsafe { (*self.buffer[idx].get()).assume_init_read() };
            out.push(val);
        }

        // Giải phóng toàn bộ `n` slot đã đọc trong 1 lệnh `Release` duy nhất
        self.head.store(head.wrapping_add(n), Ordering::Release);
        n
    }
}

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
// KHỐI 3 [CẬP NHẬT]: BENCHMARK BATCH PUSH/POP + ADAPTIVE BACKOFF
// =========================================================================
fn main() {
    const CAPACITY: usize = 1 << 16; // 65,536 slots
    const BATCH_SIZE: usize = 256; // Kích thước mỗi lô đẩy/kéo
    const TOTAL_EVENTS: u64 = 10_000_000;

    let ring = Arc::new(SpscRingBuffer::<u64>::new(CAPACITY));
    let ring_prod = Arc::clone(&ring);
    let ring_cons = Arc::clone(&ring);

    println!(
        "[bolt-ring] Benchmark Batch ({}) + Backoff ({} events)...",
        BATCH_SIZE, TOTAL_EVENTS
    );

    let start = Instant::now();

    let producer = thread::spawn(move || {
        let mut batch = [0u64; BATCH_SIZE];
        let mut next_val: u64 = 0;
        let mut backoff = Backoff::new();

        while next_val < TOTAL_EVENTS {
            let remain = (TOTAL_EVENTS - next_val) as usize;
            let want = remain.min(BATCH_SIZE);
            for i in 0..want {
                batch[i] = next_val + (i as u64);
            }

            let mut pushed = 0usize;
            while pushed < want {
                let n = ring_prod.push_batch(&batch[pushed..want]);
                if n > 0 {
                    pushed += n;
                    backoff.reset();
                } else {
                    backoff.snooze();
                }
            }
            next_val += want as u64;
        }
    });

    let consumer = thread::spawn(move || {
        let mut sum: u64 = 0;
        let mut received: u64 = 0;
        let mut buf = Vec::with_capacity(BATCH_SIZE);
        let mut backoff = Backoff::new();

        while received < TOTAL_EVENTS {
            buf.clear();
            let remain = (TOTAL_EVENTS - received) as usize;
            let n = ring_cons.pop_batch(&mut buf, remain.min(BATCH_SIZE));
            if n > 0 {
                for (offset, v) in buf.iter().enumerate() {
                    debug_assert_eq!(*v, received + (offset as u64));
                    sum = sum.wrapping_add(*v);
                }
                received += n as u64;
                backoff.reset();
            } else {
                backoff.snooze();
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

// Sang Bước 2 của bolt-ring: Chống False Sharing trên Cache Line 64 bytes (#[repr(align(64))]) & Cached Shadow Indices.

// Vì sao Bước 1 bị chậm hơn tiềm năng thật của Lock-Free?
// False Sharing (Tranh chấp cache line): Trong CPU x86_64, một cache line có kích thước 64 bytes. Nếu head và tail nằm gần nhau trong cùng 1 cache line, mỗi khi Producer sửa tail ở Core A thì phần cứng MESI cache coherence sẽ đánh dấu cache line đó là invalid ở Core B (nơi Consumer đang đọc head), buộc Core B phải nạp lại từ cache tầng dưới/RAM dù head không hề đổi.

// Đọc atomic xuyên luồng quá thường xuyên: Mỗi lần try_push() gọi self.head.load(Ordering::Acquire), nó lại đi hỏi trạng thái thực tế của head từ luồng Consumer. Ở Bước 2, Producer giữ thêm 1 biến cached_head cục bộ — chỉ khi thấy hết chỗ trống theo cached_head mới chịu đi đọc self.head.load(Ordering::Acquire) để cập nhật số chỗ trống thực tế (tương tự cached_tail cho Consumer).

use std::cell::{Cell, UnsafeCell}; // [MỚI] Cell lưu chỉ số cache cục bộ (cached_head / cached_tail) cho từng luồng
use std::mem::MaybeUninit;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Instant;

// =========================================================================
// KHỐI 1 [MỚI]: WRAPPER CĂN LỀ 64 BYTES (CHỐNG FALSE SHARING GIỮA CÁC NHÂN CPU)
// =========================================================================
#[repr(align(64))] // [MỚI] Ép từng biến nguyên tử nằm riêng trên 1 Cache Line 64 bytes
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

// =========================================================================
// KHỐI 2 [CẬP NHẬT]: SPSC RING BUFFER CHỐNG FALSE SHARING + CACHED INDICES
// =========================================================================
pub struct SpscRingBuffer<T> {
    buffer: Box<[UnsafeCell<MaybeUninit<T>>]>,
    mask: usize,
    // [MỚI] Tách `head` và `tail` sang 2 cache line 64-byte độc lập để 2 nhân CPU không giật cache của nhau
    head: CacheAlignedAtomicUsize,
    tail: CacheAlignedAtomicUsize,
    // [MỚI] Bộ nhớ đệm chỉ số phía đối diện giúp giảm số lần đọc `Acquire` xuyên nhân CPU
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

        // [MỚI] Kiểm tra chỗ trống qua `cached_head` trước; chỉ khi thấy đầy mới `Acquire` `self.head` thật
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

    #[inline]
    pub fn try_pop(&self) -> Option<T> {
        let head = self.head.load(Ordering::Relaxed);

        // [MỚI] Kiểm tra dữ liệu qua `cached_tail` trước; chỉ khi thấy rỗng mới `Acquire` `self.tail` thật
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
// KHỐI 3: BENCHMARK 10 TRIỆU SỰ KIỆN (0 MUTEX + 64B ALIGNED + CACHED)
// =========================================================================
fn main() {
    const CAPACITY: usize = 1 << 16; // 65,536 slots
    const TOTAL_EVENTS: u64 = 10_000_000;

    let ring = Arc::new(SpscRingBuffer::<u64>::new(CAPACITY));
    let ring_prod = Arc::clone(&ring);
    let ring_cons = Arc::clone(&ring);

    println!(
        "[bolt-ring] Benchmark SPSC 64B-Aligned + Cached ({} slots, {} events)...",
        CAPACITY, TOTAL_EVENTS
    );

    let start = Instant::now();

    let producer = thread::spawn(move || {
        for i in 0..TOTAL_EVENTS {
            let mut val = i;
            while let Err(v) = ring_prod.try_push(val) {
                val = v;
                std::hint::spin_loop();
            }
        }
    });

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

// Chạy thử Bước 2 (--release):
// PowerShell

// cargo run --release

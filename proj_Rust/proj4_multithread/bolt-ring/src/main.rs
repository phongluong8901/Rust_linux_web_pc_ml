// 254.57 triệu ops/sec (10 triệu sự kiện xong trong 0.0393 giây) nhờ đẩy/kéo theo lô 256 phần tử và backoff thích ứng.

// Sang Bước 4 (Bước cuối của bolt-ring): Multi-Consumer Event Bus (kiểu LMAX Disruptor).

// Cơ chế cốt lõi của Disruptor Event Bus:1 Producer ghi nối tiếp sự kiện vào mảng vòng (tail tăng dần).$M$ Consumer mỗi luồng giữ một cursor (head_i) riêng căn lề 64-byte (CacheAlignedAtomicUsize) để đọc độc lập toàn bộ luồng sự kiện mà không cần copy dữ liệu cho từng Consumer (T: Copy).Chống ghi đè (Gating): Producer chỉ được ghi đè vào slot khi vị trí mới không vượt qua min_cursor (chỉ số đọc chậm nhất trong tất cả các Consumer), bảo đảm không bao giờ ghi đè lên dữ liệu mà bất kỳ Consumer nào chưa kịp đọc.

use std::cell::UnsafeCell;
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
}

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
// KHỐI 2: MULTI-CONSUMER EVENT BUS (KIỂU LMAX DISRUPTOR, 0 MUTEX)
// =========================================================================
pub struct EventBus<T: Copy> {
    buffer: Box<[UnsafeCell<MaybeUninit<T>>]>,
    mask: usize,
    tail: CacheAlignedAtomicUsize,
    consumer_cursors: Vec<Arc<CacheAlignedAtomicUsize>>,
}

unsafe impl<T: Copy + Send> Sync for EventBus<T> {}
unsafe impl<T: Copy + Send> Send for EventBus<T> {}

pub struct ConsumerHandle<T: Copy> {
    bus: Arc<EventBus<T>>,
    cursor: Arc<CacheAlignedAtomicUsize>,
    next_seq: usize,
}

impl<T: Copy> EventBus<T> {
    pub fn new(capacity: usize, num_consumers: usize) -> (Arc<Self>, Vec<ConsumerHandle<T>>) {
        assert!(
            capacity >= 2 && capacity.is_power_of_two(),
            "Capacity bat buoc phai la luy thua cua 2"
        );
        assert!(num_consumers > 0, "Can it nhat 1 consumer");

        let mut vec = Vec::with_capacity(capacity);
        for _ in 0..capacity {
            vec.push(UnsafeCell::new(MaybeUninit::uninit()));
        }

        let mut cursors = Vec::with_capacity(num_consumers);
        for _ in 0..num_consumers {
            cursors.push(Arc::new(CacheAlignedAtomicUsize::new(0)));
        }

        let bus = Arc::new(Self {
            buffer: vec.into_boxed_slice(),
            mask: capacity - 1,
            tail: CacheAlignedAtomicUsize::new(0),
            consumer_cursors: cursors.clone(),
        });

        let handles = cursors
            .into_iter()
            .map(|cursor| ConsumerHandle {
                bus: Arc::clone(&bus),
                cursor,
                next_seq: 0,
            })
            .collect();

        (bus, handles)
    }

    #[inline]
    fn min_consumer_cursor(&self) -> usize {
        let mut min_c = usize::MAX;
        for c in &self.consumer_cursors {
            let pos = c.load(Ordering::Acquire);
            if pos.wrapping_sub(min_c) > (usize::MAX >> 1) {
                min_c = pos;
            }
        }
        if min_c == usize::MAX {
            0
        } else {
            min_c
        }
    }

    pub fn publish_batch(&self, items: &[T]) -> usize {
        if items.is_empty() {
            return 0;
        }
        let tail = self.tail.load(Ordering::Relaxed);
        let cap = self.buffer.len();
        let gating = self.min_consumer_cursor();
        let avail = cap - tail.wrapping_sub(gating);
        if avail == 0 {
            return 0;
        }

        let n = items.len().min(avail);
        for (i, &item) in items[..n].iter().enumerate() {
            let idx = tail.wrapping_add(i) & self.mask;
            unsafe {
                (*self.buffer[idx].get()).write(item);
            }
        }

        self.tail.store(tail.wrapping_add(n), Ordering::Release);
        n
    }
}

impl<T: Copy> ConsumerHandle<T> {
    pub fn poll_batch(&mut self, out: &mut Vec<T>, max_items: usize) -> usize {
        if max_items == 0 {
            return 0;
        }
        let avail_tail = self.bus.tail.load(Ordering::Acquire);
        let avail = avail_tail.wrapping_sub(self.next_seq);
        if avail == 0 {
            return 0;
        }

        let n = max_items.min(avail);
        out.reserve(n);
        for i in 0..n {
            let idx = self.next_seq.wrapping_add(i) & self.bus.mask;
            let val = unsafe { (*self.bus.buffer[idx].get()).assume_init_read() };
            out.push(val);
        }

        self.next_seq = self.next_seq.wrapping_add(n);
        self.cursor.store(self.next_seq, Ordering::Release);
        n
    }
}

// =========================================================================
// KHỐI 3: BENCHMARK 1 PRODUCER -> 3 CONSUMERS ĐỌC SONG SONG (0 MUTEX)
// =========================================================================
fn main() {
    const CAPACITY: usize = 1 << 16; // 65,536 slots
    const BATCH_SIZE: usize = 256;
    const NUM_CONSUMERS: usize = 3;
    const TOTAL_EVENTS: u64 = 5_000_000;

    let (bus, handles) = EventBus::<u64>::new(CAPACITY, NUM_CONSUMERS);
    let prod_bus = Arc::clone(&bus);

    println!(
        "[bolt-ring] Disruptor Event Bus: 1 Producer -> {} Consumers ({} events/consumer)...",
        NUM_CONSUMERS, TOTAL_EVENTS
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
                let n = prod_bus.publish_batch(&batch[pushed..want]);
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

    let mut consumer_threads = Vec::with_capacity(NUM_CONSUMERS);
    for (cid, mut handle) in handles.into_iter().enumerate() {
        consumer_threads.push(thread::spawn(move || {
            let mut sum: u64 = 0;
            let mut received: u64 = 0;
            let mut buf = Vec::with_capacity(BATCH_SIZE);
            let mut backoff = Backoff::new();

            while received < TOTAL_EVENTS {
                buf.clear();
                let remain = (TOTAL_EVENTS - received) as usize;
                let n = handle.poll_batch(&mut buf, remain.min(BATCH_SIZE));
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
            (cid, sum)
        }));
    }

    producer.join().unwrap();

    let expected_sum = (TOTAL_EVENTS - 1) * TOTAL_EVENTS / 2;
    for th in consumer_threads {
        let (cid, sum) = th.join().unwrap();
        assert_eq!(sum, expected_sum, "Consumer #{} bi lech du lieu!", cid);
    }

    let elapsed = start.elapsed().as_secs_f64();
    let total_ops = (TOTAL_EVENTS as f64) * (1.0 + NUM_CONSUMERS as f64);
    let throughput = (total_ops / elapsed) / 1_000_000.0;

    println!(
        "[bolt-ring] Hoan tat ({} Consumers nhan du {}M events) trong {:.4}s | Tong thong luong: {:.2} trieu ops/sec!",
        NUM_CONSUMERS,
        TOTAL_EVENTS / 1_000_000,
        elapsed,
        throughput
    );
}

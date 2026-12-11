use crossbeam_channel::{bounded, unbounded};
use std::env;
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering}; // [MỚI] Kiểu số nguyên an toàn đa luồng không cần khóa Mutex
use std::sync::Arc;
use std::thread;
use std::time::Instant;
use walkdir::{DirEntry, WalkDir};

struct MatchResult {
    path: PathBuf,
    line_num: usize,
    content: String,
}

// [MỚI] Hàm kiểm tra xem thư mục có nên bỏ qua không
fn is_ignored(entry: &DirEntry) -> bool {
    entry
        .file_name()
        .to_str()
        .map(|name| name == "target" || name == ".git" || name == "node_modules")
        .unwrap_or(false)
}

fn main() {
    let args: Vec<String> = env::args().collect();
    if args.len() < 3 {
        eprintln!("Cách dùng: cargo run --release -- <từ_khóa> <thư_mục>");
        return;
    }

    let query = Arc::new(args[1].clone());
    let root_dir = args[2].clone();
    let start = Instant::now();

    // [MỚI] Bộ đếm số file đã quét, bọc trong Arc để 4 worker cùng tăng biến này lên
    let files_scanned = Arc::new(AtomicUsize::new(0));

    let (job_tx, job_rx) = bounded::<PathBuf>(1000);
    let (res_tx, res_rx) = unbounded::<MatchResult>();

    let mut handles = Vec::new();
    for _ in 0..4 {
        let rx = job_rx.clone();
        let tx = res_tx.clone();
        let q = Arc::clone(&query);
        let counter = Arc::clone(&files_scanned); // [MỚI] Phát thẻ đếm cho từng worker

        let handle = thread::spawn(move || {
            for path in rx {
                if let Ok(file) = File::open(&path) {
                    // [MỚI] Cộng 1 vào bộ đếm chung ở cấp độ phần cứng CPU (không gây nghẽn lock)
                    counter.fetch_add(1, Ordering::Relaxed);

                    let reader = BufReader::new(file);
                    for (idx, line) in reader.lines().enumerate() {
                        if let Ok(text) = line {
                            if text.contains(q.as_str()) {
                                let _ = tx.send(MatchResult {
                                    path: path.clone(),
                                    line_num: idx + 1,
                                    content: text.trim().to_string(),
                                });
                            }
                        }
                    }
                }
            }
        });
        handles.push(handle);
    }

    drop(res_tx);

    let producer = thread::spawn(move || {
        // [MỚI] filter_entry chặn ngay từ cửa thư mục: gặp `target` là nhảy qua luôn, không đi vào trong
        let walker = WalkDir::new(root_dir)
            .into_iter()
            .filter_entry(|e| !is_ignored(e));

        for entry in walker.filter_map(|e| e.ok()) {
            if entry.file_type().is_file() {
                if job_tx.send(entry.into_path()).is_err() {
                    break;
                }
            }
        }
    });

    let mut count = 0;
    for res in res_rx {
        println!("{}:{}: {}", res.path.display(), res.line_num, res.content);
        count += 1;
    }

    producer.join().unwrap();
    for h in handles {
        h.join().unwrap();
    }

    // [MỚI] Đọc tổng số file từ AtomicUsize
    let total_files = files_scanned.load(Ordering::Relaxed);
    println!(
        "\n--- Tìm thấy {} kết quả trong {} files ({:?}) ---",
        count,
        total_files,
        start.elapsed()
    );
}

// Bỏ qua thư mục rác (target, .git) + Đếm file bằng AtomicUsize
// filter_entry vs filter: filter vẫn chui vào target/ đọc hết hàng nghìn file rồi mới lọc bỏ; còn filter_entry cắt đứt nguyên cả nhánh thư mục target/ ngay từ ngoài cửa -> tốc độ nhảy vọt.

// AtomicUsize::fetch_add(1, Ordering::Relaxed): Nếu 4 thread cùng làm count += 1 trên biến usize thường, Rust sẽ cấm biên dịch vì sợ 2 thread ghi đè lên nhau. AtomicUsize dùng lệnh nguyên tử (atomic instruction) trực tiếp của CPU để cộng dồn an toàn mà nhanh hơn Mutex hàng chục lần.

// Khi hàm có 1 tham số: |e| e.ok() (nhận vào e, gọi e.ok()).
// Khi hàm không có tham số nào, 2 dấu gạch đứng dính sát vào nhau thành ||: đó chính là move || { ... }.

// 2. .unwrap() và .unwrap_or(...) là gì? (Cách mở hộp trong Rust)
// Trong Rust, những thứ có thể rỗng hoặc có thể lỗi sẽ bị nhốt trong 2 loại "hộp":

// Hộp Option: Hoặc là có đồ Some(giá_trị), hoặc là hộp rỗng None.

// Hộp Result: Hoặc là thành công Ok(giá_trị), hoặc là thất bại Err(lỗi).

// .unwrap(): "Bóc hộp lấy đồ ra ngay cho tôi! Nếu mở ra thấy rỗng (None) hoặc lỗi (Err), cho chương trình sập (crash) luôn."

// .unwrap_or(false): "Bóc hộp lấy đồ ra; nhưng nếu mở ra thấy hộp rỗng (None) thì đừng sập, hãy lấy giá trị dự phòng là false." (Cách mở hộp an toàn).

// 1. .map(|name| name == "target" || name == ".git" || name == "node_modules")
// Trước dòng này, entry.file_name().to_str() trả về một cái hộp Option<&str> (vì tên file đôi khi chứa ký tự lỗi không chuyển sang chữ UTF-8 được, lúc đó hộp sẽ rỗng None).

// .map(...) nghĩa là: "Nếu trong hộp có tên file (name), hãy chạy hàm kiểm tra xem name có bằng "target" HOẶC ".git" HOẶC "node_modules" không (trả về true/false), rồi đóng gói kết quả true/false đó lại vào hộp."

// 3. handles.push(handle);
// Khi gọi thread::spawn(...), Rust đẻ ra một luồng chạy ngầm và trả về cho bạn một cái "điều khiển từ xa" gọi là JoinHandle (lưu vào biến handle).

// Vì vòng lặp for tạo ra 4 worker liên tiếp, ta dùng handles.push(handle) để nhét cả 4 cái điều khiển đó vào một cái mảng (Vec) cất đi, lát nữa còn biết đường gọi từng thằng dừng lại.

// 4. let producer = thread::spawn(move || {
// thread::spawn(...): Tạo một luồng mới chạy song song.

// move: Đẩy quyền sở hữu các biến bên ngoài (root_dir, job_tx) chui hẳn vào trong luồng mới này.

// || { ... }: Một hàm ẩn danh không nhận tham số nào (||), chứa toàn bộ code mà luồng producer sẽ chạy.

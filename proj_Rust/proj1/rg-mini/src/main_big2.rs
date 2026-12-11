use crossbeam_channel::{bounded, unbounded};
use std::env;
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::sync::Arc;
use std::thread;
use std::time::Instant;
use walkdir::WalkDir;

// Gói dữ liệu kết quả để gửi qua Ống 2
struct MatchResult {
    path: PathBuf,
    line_num: usize,
    content: String,
}

fn main() {
    // Đọc tham số dòng lệnh: args[1] = từ khóa, args[2] = thư mục cần tìm
    let args: Vec<String> = env::args().collect();
    if args.len() < 3 {
        eprintln!("Cách dùng: cargo run --release -- <từ_khóa> <thư_mục>");
        return;
    }

    // [MẢNH 3 - Arc]: Bọc từ khóa để 4 worker cùng đọc chung 1 vùng nhớ
    let query = Arc::new(args[1].clone());
    let root_dir = args[2].clone();
    let start = Instant::now();

    // [MẢNH 4 - Channel]: Tạo 2 đường ống
    // Ống 1: Chứa tối đa 1000 đường dẫn file chờ xử lý (đầy thì Producer tự chờ)
    let (job_tx, job_rx) = bounded::<PathBuf>(1000);
    // Ống 2: Chứa kết quả tìm thấy gửi về Main
    let (res_tx, res_rx) = unbounded::<MatchResult>();

    // Tạo 4 worker chạy song song
    let mut handles = Vec::new();
    for _ in 0..4 {
        let rx = job_rx.clone(); // Đầu nhận file từ Ống 1
        let tx = res_tx.clone(); // Đầu gửi kết quả vào Ống 2
        let q = Arc::clone(&query); // Thẻ đọc từ khóa

        // [MẢNH 2 - Thread & move]: Đẩy worker ra luồng riêng
        let handle = thread::spawn(move || {
            // Lấy từng đường dẫn file từ Ống 1 cho tới khi hết sạch
            for path in rx {
                // [MẢNH 1 - Mở file & đọc từng dòng an toàn]
                if let Ok(file) = File::open(&path) {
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

    // Hủy đầu gửi gốc ở Main để Ống 2 biết đường đóng lại khi 4 worker xong việc
    drop(res_tx);

    // Tạo 1 thread Producer chuyên đi quét thư mục và thả file vào Ống 1
    let producer = thread::spawn(move || {
        for entry in WalkDir::new(root_dir).into_iter().filter_map(|e| e.ok()) {
            if entry.file_type().is_file() {
                if job_tx.send(entry.into_path()).is_err() {
                    break;
                }
            }
        }
        // Kết thúc block này, `job_tx` tự động bị drop -> báo cho 4 worker dừng vòng lặp
    });

    // Main đứng hứng kết quả từ Ống 2 và in ra ngay lập tức
    let mut count = 0;
    for res in res_rx {
        println!("{}:{}: {}", res.path.display(), res.line_num, res.content);
        count += 1;
    }

    // [MẢNH 2 - .join()]: Chờ toàn bộ luồng phụ kết thúc gọn gàng
    producer.join().unwrap();
    for h in handles {
        h.join().unwrap();
    }

    println!(
        "\n--- Tìm thấy {} kết quả trong {:?} ---",
        count,
        start.elapsed()
    );
}

// Giờ bạn nhìn lại code của Project 1 sẽ thấy không còn dòng nào lạ nữa—tất cả chỉ là 4 mảnh bạn vừa chạy ở Bước 1–4 lắp lại với nhau theo dây chuyền:

// Producer (1 thread): Dùng WalkDir quét thư mục, nhét đường dẫn file vào Ống 1 (job_tx).

// Workers (4 threads): Lấy file từ Ống 1 (job_rx), mở file đọc từng dòng (Bước 1), so khớp với từ khóa dùng chung qua Arc (Bước 3), rồi bắn kết quả vào Ống 2 (res_tx) (Bước 4).

// Main thread: Hứng kết quả từ Ống 2 (res_rx) in ra màn hình, cuối cùng gọi .join() chờ tất cả nghỉ làm (Bước 2).

use crossbeam_channel::{bounded, unbounded}; // Import 2 loại channel: có giới hạn (bounded) và không giới hạn (unbounded)
use std::env; // Đọc tham số dòng lệnh (CLI arguments)
use std::fs::File; // Mở file từ hệ thống tệp
use std::io::{BufRead, BufReader}; // Đọc file theo từng dòng qua bộ đệm (tránh load cả file vào RAM)
use std::path::PathBuf; // Kiểu dữ liệu sở hữu (owned) cho đường dẫn file (giống String của Path)
use std::sync::Arc; // Atomic Reference Counting: con trỏ thông minh cho phép nhiều thread cùng đọc chung 1 dữ liệu
use std::thread; // Thư viện tạo và quản lý OS threads
use std::time::Instant; // Đo thời gian thực thi chính xác
use walkdir::WalkDir; // Crate duyệt cây thư mục đệ quy

struct MatchResult {
    // Struct chứa thông tin 1 dòng tìm thấy để gửi qua channel
    path: PathBuf, // Đường dẫn file (phải là PathBuf sở hữu dữ liệu mới gửi sang thread khác được)
    line_num: usize, // Số thứ tự dòng (usize tự co giãn theo kiến trúc 32-bit/64-bit)
    content: String, // Nội dung dòng khớp từ khóa
}

fn main() {
    let args: Vec<String> = env::args().collect(); // Gom toàn bộ tham số dòng lệnh thành 1 mảng động (Vector)
    if args.len() < 3 {
        // args[0] là tên file chạy, args[1] là từ khóa, args[2] là thư mục
        eprintln!("Cách dùng: cargo run --release -- <từ_khóa> <thư_mục>");
        std::process::exit(1); // Thoát chương trình với mã lỗi 1
    }

    let query = Arc::new(args[1].clone()); // Bọc từ khóa vào Arc để chia sẻ read-only cho nhiều worker mà không tốn RAM copy chuỗi
    let root_dir = args[2].clone(); // Lấy đường dẫn thư mục gốc (clone ra để sở hữu riêng, chuẩn bị move vào thread Producer)
    let start_time = Instant::now(); // Bấm giờ bắt đầu chạy

    // 1. Tạo channels (tx = transmitter/người gửi, rx = receiver/người nhận)
    let (job_tx, job_rx) = bounded::<PathBuf>(1000); // Channel chứa tối đa 1000 đường dẫn; đầy thì Producer tự chờ (backpressure)
    let (res_tx, res_rx) = unbounded::<MatchResult>(); // Channel nhận kết quả không giới hạn sức chứa

    // 2. Xác định số lượng worker theo số nhân CPU
    let num_workers = thread::available_parallelism() // Hỏi OS xem máy có bao nhiêu luồng CPU khả dụng (trả về Result)
        .map(|n| n.get()) // Nếu lấy được, trích xuất số nguyên usize bên trong
        .unwrap_or(4); // Nếu OS không cho biết, mặc định dùng 4 threads

    // 3. Khởi tạo Worker Pool
    let mut handles = Vec::with_capacity(num_workers); // Tạo Vector cấp phát sẵn bộ nhớ chứa handle của các thread (tránh reallocate)
    for _ in 0..num_workers {
        // Lặp N lần để đẻ ra N worker thread
        let rx = job_rx.clone(); // Clone đầu nhận (crossbeam hỗ trợ MPMC - nhiều worker cùng tranh nhau đọc 1 channel)
        let tx = res_tx.clone(); // Clone đầu gửi kết quả để mỗi worker có 1 bản riêng
        let q = Arc::clone(&query); // Tăng bộ đếm tham chiếu của Arc lên 1 (siêu nhẹ, chỉ tốn vài nanosecond)

        let handle = thread::spawn(move || {
            // Tạo OS thread mới; từ khóa `move` ép closure chiếm quyền sở hữu rx, tx, q
            // Vòng lặp tự động kết thúc khi mọi job_tx bị drop và channel rỗng
            for path in rx {
                if let Ok(file) = File::open(&path) {
                    // Mở file (mượn &path để không mất quyền sở hữu); bỏ qua nếu không có quyền đọc
                    let reader = BufReader::new(file); // Bọc file vào BufReader để đọc theo buffer 8KB thay vì đọc từng byte
                    for (idx, line) in reader.lines().enumerate() {
                        // Bọc file vào BufReader để đọc theo buffer 8KB thay vì đọc từng byte
                        // Bỏ qua file nhị phân (không phải UTF-8) một cách an toàn
                        if let Ok(text) = line {
                            if text.contains(q.as_str()) {
                                // Kiểm tra dòng có chứa từ khóa không (mượn &str từ Arc<String>)
                                let _ = tx.send(MatchResult {
                                    path: path.clone(), // Clone đường dẫn cho kết quả này (vì 1 file có thể khớp nhiều dòng)
                                    line_num: idx + 1,  // Đổi chỉ số 0-based thành số dòng 1-based
                                    content: text.trim().to_string(), // Cắt khoảng trắng thừa 2 đầu và chuyển thành String sở hữu
                                });
                            }
                        }
                    }
                }
            }
        });
        handles.push(handle); // Lưu handle của thread vào danh sách để cuối chương trình chờ (join)
    }

    // Quan trọng: Drop bản gốc res_tx ở main thread.
    // Nếu quên dòng này, vòng lặp thu thập kết quả bên dưới sẽ treo vĩnh viễn!
    drop(res_tx);

    // 4. Chạy Producer trên một thread riêng để Main thread rảnh tay in kết quả
    let producer = thread::spawn(move || {
        // Chuyển quyền sở hữu `root_dir` và `job_tx` vào thread Producer
        for entry in WalkDir::new(root_dir).into_iter().filter_map(|e| e.ok()) {
            // Duyệt đệ quy, lọc bỏ các thư mục bị lỗi quyền truy cập
            if entry.file_type().is_file() {
                // Chỉ xử lý file thường (bỏ qua thư mục, symlink)
                if job_tx.send(entry.into_path()).is_err() {
                    // Chuyển PathBuf vào channel (move, zero-copy); nếu toàn bộ worker đã chết thì thoát
                    break;
                }
            }
        }
        // job_tx tự động bị drop tại đây -> báo hiệu cho toàn bộ worker dừng lại
    });

    // 5. Collector: Main thread vừa chờ vừa in kết quả real-time
    let mut total_matches = 0; // Biến đếm tổng số dòng tìm thấy (có `mut` mới sửa được giá trị)
    for res in res_rx {
        // Block chờ nhận từng MatchResult; tự thoát khi tất cả worker đã chạy xong và drop `tx`
        println!("{}:{}: {}", res.path.display(), res.line_num, res.content);
        total_matches += 1;
    }

    // 6. Chờ tất cả các thread dọn dẹp xong (tránh main thoát sớm làm đứt ngang thread con)
    producer.join().unwrap(); // Chờ thread Producer kết thúc hoàn toàn
    for h in handles {
        // Duyệt qua từng worker handle (move từng phần tử ra khỏi Vec)
        h.join().unwrap(); // Chờ từng worker kết thúc hoàn toàn
    }

    println!(
        "\n--- Hoàn thành: {} kết quả trong {:?} ({} threads) ---",
        total_matches,
        start_time.elapsed(), // Tính khoảng thời gian từ lúc bấm giờ `Instant::now()` đến hiện tại
        num_workers
    );
}

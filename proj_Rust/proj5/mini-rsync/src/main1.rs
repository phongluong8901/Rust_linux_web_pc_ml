// Nhập các kiểu cốt lõi từ crate `notify`:
// - `Config`: cấu hình watcher
// - `EventKind`: phân loại sự kiện (tạo, sửa, xóa...)
// - `RecommendedWatcher`: tự chọn cơ chế OS tối ưu (ReadDirectoryChangesW trên Windows, inotify trên Linux)
// - `RecursiveMode`: chế độ theo dõi đệ quy cả thư mục con
// - `Watcher`: trait định nghĩa hàm `.watch(...)`
use notify::{Config, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
// Nhập `HashMap` để lưu mốc thời gian sự kiện gần nhất của từng đường dẫn file (phục vụ debounce).
use std::collections::HashMap;
// Nhập `fs` để tạo thư mục nguồn và đọc metadata (kích thước file).
use std::fs;
// Nhập `Path` (tham chiếu đường dẫn) và `PathBuf` (đường dẫn sở hữu dữ liệu dùng làm key trong HashMap).
use std::path::{Path, PathBuf};
// Nhập kênh MPSC chuẩn của Rust để nhận sự kiện từ luồng nền của `notify`.
use std::sync::mpsc::channel;
// Nhập `Duration` (khoảng thời gian) và `Instant` (mốc thời gian đơn điệu) để tính khoảng cách giữa 2 sự kiện.
use std::time::{Duration, Instant};

// Khai báo tên thư mục nguồn sẽ được theo dõi thời gian thực.
const WATCH_DIR: &str = "sync_src";
// Ngưỡng chống lặp sự kiện (debounce): bỏ qua sự kiện trùng trên cùng 1 file trong vòng 150ms.
const DEBOUNCE_MS: u64 = 150;

// Hàm `main` trả về `Result` với kiểu lỗi tổng quát `Box<dyn Error>` để dùng toán tử `?`.
fn main() -> Result<(), Box<dyn std::error::Error>> {
    // 1. Chuyển chuỗi `WATCH_DIR` thành kiểu `&Path`.
    let watch_path = Path::new(WATCH_DIR);
    // Kiểm tra nếu thư mục `sync_src` chưa tồn tại trên đĩa:
    if !watch_path.exists() {
        // Tự động tạo thư mục (và các thư mục cha nếu cần).
        fs::create_dir_all(watch_path)?;
        // In thông báo đã tạo thư mục mẫu.
        println!("[mini-rsync] Da tao thu muc mau: ./{}", WATCH_DIR);
    }

    // 2. Tạo cặp đầu gửi (`tx`) và đầu nhận (`rx`) cho kênh MPSC.
    let (tx, rx) = channel();
    // Khởi tạo `RecommendedWatcher`, truyền đầu gửi `tx` để OS đẩy sự kiện vào kênh khi file thay đổi.
    let mut watcher = RecommendedWatcher::new(tx, Config::default())?;
    // Đăng ký theo dõi `watch_path` ở chế độ đệ quy (`RecursiveMode::Recursive` — gồm cả thư mục con).
    watcher.watch(watch_path, RecursiveMode::Recursive)?;

    // In thông báo chương trình đã sẵn sàng lắng nghe.
    println!(
        "[mini-rsync] Dang theo doi real-time: ./{} (Bam Ctrl+C de dung)\n",
        WATCH_DIR
    );

    // Tạo bảng băm lưu `Đường dẫn file -> Mốc thời gian xử lý gần nhất` để lọc sự kiện trùng.
    let mut last_seen: HashMap<PathBuf, Instant> = HashMap::new();

    // 3. Vòng lặp chặn (blocking) đọc từng sự kiện được đẩy vào đầu nhận `rx`.
    for res in rx {
        // Kiểm tra kết quả nhận được là sự kiện hợp lệ (`Ok`) hay lỗi watcher (`Err`).
        match res {
            // Khi nhận được một sự kiện thay đổi hệ thống file:
            Ok(event) => {
                // Phân loại `event.kind` thành nhãn chuỗi ngắn gọn.
                let action = match event.kind {
                    // Sự kiện tạo file mới.
                    EventKind::Create(_) => "CREATE",
                    // Sự kiện ghi/sửa nội dung file.
                    EventKind::Modify(_) => "MODIFY",
                    // Sự kiện xóa file.
                    EventKind::Remove(_) => "REMOVE",
                    // Bỏ qua mọi sự kiện khác (như Access/Other) và sang vòng lặp kế tiếp.
                    _ => continue,
                };

                // Một sự kiện OS có thể chứa 1 hoặc nhiều đường dẫn (vd: đổi tên file), nên duyệt từng `path`.
                for path in event.paths {
                    // Nếu đường dẫn là thư mục thì bỏ qua, vì chỉ cần đồng bộ file.
                    if path.is_dir() {
                        continue;
                    }

                    // Lấy mốc thời gian hiện tại để kiểm tra debounce.
                    let now = Instant::now();
                    // Tra xem file này vừa có sự kiện gần đây chưa:
                    if let Some(prev) = last_seen.get(&path) {
                        // Nếu khoảng cách nhỏ hơn `DEBOUNCE_MS` (150ms) thì bỏ qua (tránh Windows bắn 2-3 event Modify liên tiếp).
                        if now.duration_since(*prev) < Duration::from_millis(DEBOUNCE_MS) {
                            continue;
                        }
                    }
                    // Cập nhật mốc thời gian mới nhất cho đường dẫn này vào `HashMap`.
                    last_seen.insert(path.clone(), now);

                    // Đọc metadata của file để lấy kích thước theo byte; nếu lỗi (do file vừa bị xóa) thì ghi `"da xoa"`.
                    let size_info = match fs::metadata(&path) {
                        // File còn tồn tại -> định dạng kích thước tính bằng bytes.
                        Ok(meta) => format!("{} bytes", meta.len()),
                        // File không còn tồn tại -> đánh dấu đã xóa.
                        Err(_) => "da xoa".to_string(),
                    };

                    // In log căn lề trái 6 ký tự cho nhãn hành động, kèm đường dẫn và kích thước.
                    println!("  [{:<6}] {:?} ({})", action, path, size_info);
                }
            }
            // Nếu luồng watcher gặp lỗi hệ thống thì in ra `stderr`.
            Err(e) => eprintln!("[Watcher] Loi: {:?}", e),
        }
    }

    // Trả về `Ok(())` nếu kênh đóng và vòng lặp kết thúc.
    Ok(())
}

// Chạy thử Bước 1:
// Chạy chương trình ở terminal hiện tại:

// PowerShell

// cargo run
// Mở một cửa sổ PowerShell khác (hoặc File Explorer), thử tạo/sửa/xóa 1 file trong thư mục mini-rsync\sync_src:

// PowerShell

// Set-Content .\sync_src\test.txt "hello mini-rsync"
// Add-Content .\sync_src\test.txt "dong thu hai"
// Remove-Item .\sync_src\test.txt
// Xem terminal có bắt đủ 3 sự kiện CREATE → MODIFY → REMOVE mượt mà không rồi báo

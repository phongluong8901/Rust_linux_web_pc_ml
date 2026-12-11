use notify::{Config, RecommendedWatcher, RecursiveMode, Watcher};
use std::path::Path;
use std::sync::mpsc::channel;

fn main() {
    // 1. Tạo đường ống (tx, rx) để OS bắn sự kiện thay đổi file về
    let (tx, rx) = channel();

    // 2. Khởi tạo bộ theo dõi dùng cơ chế gốc nhanh nhất của OS hiện tại
    let mut watcher =
        RecommendedWatcher::new(tx, Config::default()).expect("Không khởi tạo được bộ theo dõi OS");

    // 3. Gắn "camera giám sát" vào thư mục `src` (Recursive = soi cả thư mục con bên trong)
    let thu_muc = Path::new("src");
    watcher
        .watch(thu_muc, RecursiveMode::Recursive)
        .expect("Không theo dõi được thư mục");

    println!(
        "Đang canh gác thư mục {:?}... Hãy thử lưu hoặc tạo file trong src/!",
        thu_muc
    );

    // 4. Đứng chờ ở đầu nhận `rx`: hễ OS báo có biến là xử lý ngay
    for res in rx {
        match res {
            Ok(event) => {
                // Lọc lấy 3 sự kiện chính: Tạo mới (Create), Sửa (Modify), Xóa (Remove)
                if event.kind.is_create() || event.kind.is_modify() || event.kind.is_remove() {
                    println!(
                        "[OS Báo] Hành động: {:?} | Đường dẫn: {:?}",
                        event.kind, event.paths
                    );
                }
            }
            Err(e) => println!("[!] Lỗi giám sát: {:?}", e),
        }
    }
}

// Nếu bạn tự viết vòng lặp loop để quét ổ cứng mỗi giây xem file có đổi không thì rất tốn CPU. Thay vào đó, crate notify cắm thẳng vào API của nhân hệ điều hành (ReadDirectoryChangesW trên Windows và inotify trên Linux). Khi không ai đụng vào file, chương trình ngủ yên 0% CPU; hễ bạn vừa bấm Ctrl + S lưu file, OS lập tức bắn sự kiện qua một chiếc Channel (tx / rx) — đúng cái ống bạn đã học ở Project 1.

// RecommendedWatcher::new(tx, ...): Bạn đưa đầu gửi tx vào tay watcher. Từ khoảnh khắc này, một luồng ngầm của OS sẽ canh chừng ổ cứng và tự đẩy từng gói Event vào tx mỗi khi file thay đổi.

// Vòng đời của biến watcher: Lưu ý rằng biến watcher phải được giữ sống trong main. Nếu bạn tạo nó trong một hàm phụ mà không trả ra ngoài, Rust sẽ tự hủy (drop) nó ngay khi hàm đó kết thúc và hệ điều hành cũng ngừng theo dõi luôn.

// Tại sao lọc is_create / is_modify / is_remove: Hệ điều hành bắn ra rất nhiều sự kiện phụ (như chỉ mở file ra đọc Access). Lọc trước giúp bạn chỉ bắt đúng lúc code hoặc file cấu hình thực sự bị sửa để chuẩn bị kích hoạt Auto-Restart ở Bước 5.

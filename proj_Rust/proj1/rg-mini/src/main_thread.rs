use std::thread;
use std::time::Duration;

fn main() {
    let ten_file = String::from("src/main.rs");

    // Tạo 1 luồng (thread) phụ chạy song song với main
    let handle = thread::spawn(move || {
        for i in 1..=3 {
            println!("[Thread phụ] Đang xử lý {} - bước {}", ten_file, i);
            thread::sleep(Duration::from_millis(500)); // Ngủ 0.5 giây
        }
    });

    // Luồng main vẫn chạy tiếp ngay lập tức, không chờ thread phụ
    for i in 1..=3 {
        println!("[Main] Đang làm việc khác - bước {}", i);
        thread::sleep(Duration::from_millis(300)); // Ngủ 0.3 giây
    }

    // Bắt luồng main đứng chờ thread phụ chạy xong hết rồi mới được thoát
    handle.join().unwrap();
    println!("--- Xong hết cả 2 luồng! ---");
}

// Kết quả in ra xen kẽ nhau: [Main] và [Thread phụ] sẽ in lộn xộn theo tốc độ ngủ (300ms vs 500ms) vì chúng chạy song song thật sự.

// Tại sao phải có move ||: Biến ten_file được tạo ở main. Rust sợ rằng lỡ main kết thúc trước và xóa mất ten_file trong khi Thread phụ vẫn đang đọc nó (lỗi bộ nhớ). Vì vậy, move ra lệnh: "Chuyển hẳn quyền sở hữu ten_file vào trong Thread phụ luôn".

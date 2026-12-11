use std::sync::Arc;
use std::thread;

fn main() {
    // Bọc chuỗi vào Arc để có thể chia sẻ cho nhiều thread
    let tu_khoa = Arc::new(String::from("fn main"));

    let mut handles = vec![]; // Mảng lưu các thread để lát nữa .join()

    for id in 1..=3 {
        // Tạo 1 "thẻ đọc" mới trỏ chung tới đúng vùng nhớ của `tu_khoa`
        let q = Arc::clone(&tu_khoa);

        let handle = thread::spawn(move || {
            // Mỗi thread đều đọc được `q` bình thường
            println!("[Worker {}] Đang tìm từ khóa: '{}'", id, q);
        });

        handles.push(handle);
    }

    // Chờ cả 3 worker chạy xong
    for h in handles {
        h.join().unwrap();
    }

    // Main vẫn dùng được `tu_khoa` vì nó vẫn giữ 1 thẻ đọc gốc!
    println!("--- Xong! Main vẫn đọc được: '{}' ---", tu_khoa);
}

// Arc::clone(&tu_khoa) không copy chuỗi: Nó chỉ tăng bộ đếm người dùng lên +1 (tốn vài nano giây), cực kỳ nhanh và nhẹ RAM.

// Arc chỉ cho ĐỌC (Read-only): Vì nhiều thread cùng đọc một lúc thì không bao giờ gây lỗi tranh chấp dữ liệu (data race). (Nếu muốn nhiều thread cùng SỬA 1 biến, sau này bạn sẽ bọc thêm Mutex bên trong thành Arc<Mutex<T>>, nhưng ở project rg-mini này ta chỉ cần đọc từ khóa nên Arc là đủ).

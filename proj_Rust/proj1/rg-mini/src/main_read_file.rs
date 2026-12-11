use std::fs::File;
use std::io::{BufRead, BufReader};

fn main() {
    let tu_khoa = "fn";
    let ten_file = "src/main.rs"; // Tự tìm chính file code này luôn

    // File::open trả về kiểu Result: hoặc là Ok(file), hoặc là Err(lỗi)
    if let Ok(file) = File::open(ten_file) {
        // Bọc file vào BufReader để đọc từng dòng cho nhẹ RAM
        let reader = BufReader::new(file);

        // enumerate() giúp lấy thêm số thứ tự dòng (idx bắt đầu từ 0)
        for (idx, line) in reader.lines().enumerate() {
            if let Ok(noi_dung) = line {
                if noi_dung.contains(tu_khoa) {
                    println!("Dòng {}: {}", idx + 1, noi_dung);
                }
            }
        }
    } else {
        println!("Không mở được file: {}", ten_file);
    }
}

// if let Ok(file) = File::open(...): Trong Rust không có try / catch. Mọi hàm có thể lỗi (như mở file, đọc dòng) đều trả về một cái hộp gọi là Result. Cú pháp if let Ok(biến) = ... nghĩa là: "Nếu mở hộp ra thấy thành công (Ok), thì lấy giá trị bên trong gán vào biến để dùng; còn lỗi thì bỏ qua (hoặc chạy vào else)."

// BufReader: Thay vì đọc cả file nặng 1GB vào RAM một lúc, nó đọc từng khúc nhỏ rồi cắt ra từng dòng qua .lines().

use std::thread;
use std::time::Duration;
use sysinfo::{Pid, System};

fn main() {
    // 1. Khởi tạo bộ đọc thông số OS và quét dữ liệu lần đầu
    let mut sys = System::new_all();

    // Cần chờ 0.5 giây rồi làm mới (refresh) để OS có 2 mốc thời gian tính % CPU chuẩn xác
    thread::sleep(Duration::from_millis(500));
    sys.refresh_all();

    // 2. Đọc thông số RAM toàn máy (sysinfo trả về đơn vị Byte -> chia 1024 hai lần ra MB)
    let tong_ram = sys.total_memory() / 1024 / 1024;
    let ram_da_dung = sys.used_memory() / 1024 / 1024;
    println!("=== Tài nguyên hệ thống ===");
    println!(
        "Số luồng CPU: {} | RAM đang dùng: {} MB / {} MB",
        sys.cpus().len(),
        ram_da_dung,
        tong_ram
    );

    // 3. Lấy PID của chính chương trình Rust này và soi xem nó đang ăn bao nhiêu RAM
    let my_pid = Pid::from_u32(std::process::id());
    if let Some(tien_trinh) = sys.process(my_pid) {
        println!(
            "Tiến trình hiện tại (PID {}): Tên = {:?} | Đang chiếm = {} KB",
            my_pid,
            tien_trinh.name(),
            tien_trinh.memory() / 1024
        );
    }
}

// Sang Bước 4: Đọc thông số CPU, RAM và soi tiến trình hệ thống (sysinfo crate).

// Để Watchdog biết được khi nào một tiến trình con bị ngốn tràn RAM hoặc treo cứng để khởi động lại, ta cần đọc trực tiếp chỉ số tài nguyên từ nhân hệ điều hành qua crate sysinfo (chạy đồng nhất trên cả Windows và Linux mà không cần gọi lệnh ngoài).

// Tại sao phải sleep rồi gọi sys.refresh_all(): CPU không có con số "% sử dụng tức thời" cố định; hệ điều hành phải lấy (thời gian CPU bận ở mốc 2 - mốc 1) / khoảng thời gian trôi qua. Vì vậy luôn cần quét 2 lần cách nhau một nhịp ngắn.

// std::process::id() & Pid::from_u32(...): std::process::id() lấy mã định danh tiến trình (PID) thật từ Windows/Linux dưới dạng số nguyên u32, sau đó bọc vào kiểu Pid của sysinfo để tra cứu trong bảng tiến trình của hệ điều hành.

// Độ nhẹ của binary Rust: Khi chạy xong, bạn sẽ thấy chính chương trình sys-watchdog.exe này chỉ chiếm vỏn vẹn vài MB RAM trên hệ điều hành — lý do Rust được chọn để viết các daemon/agent chạy ngầm 24/7.

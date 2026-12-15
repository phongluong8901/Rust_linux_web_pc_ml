use std::env; // Đọc tham số dòng lệnh (`list` | `watch <ten_process> <duong_dan_exe>`)
use std::process::{Child, Command}; // Khởi chạy lại ứng dụng khi phát hiện bị tắt hoặc crash
use std::thread; // Tạm ngủ giữa các chu kỳ kiểm tra (polling interval)
use std::time::Duration; // Định nghĩa khoảng thời gian chờ (giây/mili-giây)
use sysinfo::{ProcessesToUpdate, System}; // Thư viện sysinfo để quét tiến trình, RAM và CPU

// Chuẩn hóa tên tiến trình (bỏ đuôi `.exe` nếu có) để so khớp không phân biệt hoa/thường
fn normalize_proc_name(name: &str) -> String {
    let lower = name.trim().to_ascii_lowercase(); // Chuyển toàn bộ tên sang chữ thường
    lower.strip_suffix(".exe").unwrap_or(&lower).to_string() // Cắt bỏ `.exe` ở cuối nếu tồn tại
}

// Liệt kê các tiến trình đang chạy (có thể lọc theo từ khóa tên)
fn list_processes(filter: Option<&str>) {
    let mut sys = System::new(); // Khởi tạo đối tượng quản lý thông tin hệ thống rỗng
    sys.refresh_processes(ProcessesToUpdate::All, true); // Quét lần 1 để lấy danh sách tiến trình và RAM
    thread::sleep(Duration::from_millis(300)); // Chờ 300ms để sysinfo có 2 mốc thời gian tính % CPU
    sys.refresh_processes(ProcessesToUpdate::All, true); // Quét lần 2 để cập nhật chính xác mức CPU (%)

    let kw = filter.map(|s| s.to_ascii_lowercase()); // Chuyển từ khóa lọc sang chữ thường (nếu có)
    let mut rows: Vec<(u32, String, f64, f32)> = Vec::new(); // Danh sách lưu (PID, Tên, RAM_MB, CPU_%)

    for (pid, proc_info) in sys.processes() {
        // Duyệt qua từng cặp (Pid, Process) trong bảng tiến trình
        let name = proc_info.name().to_string_lossy().into_owned(); // Đổi tên tiến trình từ OsStr sang String
        if let Some(ref k) = kw {
            // Nếu người dùng có truyền từ khóa lọc
            if !name.to_ascii_lowercase().contains(k) {
                // Kiểm tra tên tiến trình có chứa từ khóa không
                continue; // Bỏ qua nếu không khớp từ khóa
            }
        }
        let ram_mb = proc_info.memory() as f64 / (1024.0 * 1024.0); // Đổi dung lượng RAM từ Byte sang Megabyte (MB)
        let cpu = proc_info.cpu_usage(); // Lấy mức chiếm dụng CPU (%) của tiến trình
        rows.push((pid.as_u32(), name, ram_mb, cpu)); // Lưu thông tin tiến trình vào danh sách kết quả
    }

    rows.sort_by(|a, b| b.2.total_cmp(&a.2)); // Sắp xếp giảm dần theo dung lượng RAM tiêu thụ

    println!("Tim thay {} tien trinh:\n", rows.len()); // In tổng số tiến trình khớp điều kiện
    println!(
        "{:<8} | {:<28} | {:>10} | {:>7}",
        "PID", "Ten tien trinh", "RAM (MB)", "CPU (%)"
    ); // Tiêu đề bảng
    println!("{}", "-".repeat(62)); // Đường kẻ ngang phân cách

    for (pid, name, ram_mb, cpu) in rows.into_iter().take(25) {
        // In tối đa 25 tiến trình ngốn RAM cao nhất
        let short_name: String = name.chars().take(28).collect(); // Cắt gọn tên tối đa 28 ký tự cho thẳng cột
        println!(
            "{:<8} | {:<28} | {:>10.1} | {:>6.1}%",
            pid, short_name, ram_mb, cpu
        ); // In từng dòng số liệu
    }
}

// Vòng lặp giám sát 1 tiến trình mục tiêu và tự khởi động lại nếu biến mất
fn watch_process(target_name: &str, exe_path: &str) {
    let target_norm = normalize_proc_name(target_name); // Chuẩn hóa tên tiến trình mục tiêu cần theo dõi
    let mut sys = System::new(); // Khởi tạo bộ theo dõi hệ thống dùng xuyên suốt vòng lặp
    let mut restart_count = 0_u32; // Bộ đếm số lần watchdog đã phải khởi động lại ứng dụng
    let mut last_child: Option<Child> = None; // Giữ handle tiến trình con vừa spawn để thu dọn trạng thái thoát

    println!("[WATCHDOG] Dang giam sat '{target_name}' (lenh khoi chay: {exe_path})"); // In thông báo bắt đầu
    println!("[WATCHDOG] Nhan Ctrl+C de dung giam sat.\n"); // Hướng dẫn dừng chương trình

    loop {
        if let Some(ref mut child) = last_child {
            // Nếu trước đó watchdog từng khởi động lại tiến trình
            let _ = child.try_wait(); // Thu dọn exit status (non-blocking) tránh giữ handle thừa trong OS
        }

        sys.refresh_processes(ProcessesToUpdate::All, true); // Cập nhật danh sách tiến trình mới nhất từ Windows

        // Tìm tiến trình đầu tiên có tên chuẩn hóa khớp với `target_norm`
        let found = sys
            .processes()
            .iter()
            .find(|(_, p)| normalize_proc_name(&p.name().to_string_lossy()) == target_norm);

        match found {
            Some((pid, proc_info)) => {
                // Trường hợp ứng dụng đang chạy bình thường
                let ram_mb = proc_info.memory() as f64 / (1024.0 * 1024.0); // Tính RAM hiện tại (MB)
                let cpu = proc_info.cpu_usage(); // Đọc mức CPU hiện tại (%)
                println!(
                    "[OK] {} (PID {}) | RAM: {:.1} MB | CPU: {:.1}% | Restarts: {}",
                    proc_info.name().to_string_lossy(),
                    pid.as_u32(),
                    ram_mb,
                    cpu,
                    restart_count
                ); // In trạng thái sống và thông số tài nguyên
            }
            None => {
                // Trường hợp không tìm thấy tiến trình (đã bị tắt hoặc crash)
                restart_count += 1; // Tăng bộ đếm số lần khôi phục
                println!(
                    "[ALERT] Phat hien '{target_name}' da tat/crash! Dang khoi dong lai (lan #{restart_count})..."
                ); // Cảnh báo phát hiện sự cố
                match Command::new(exe_path).spawn() {
                    // Gọi hệ điều hành chạy lại file thực thi `exe_path`
                    Ok(child) => {
                        // Nếu khởi chạy thành công
                        println!(
                            "[RECOVERED] Da khoi dong lai '{exe_path}' (Child PID: {})",
                            child.id()
                        ); // Báo PID mới
                        last_child = Some(child); // Lưu handle tiến trình con mới tạo
                    }
                    Err(e) => {
                        // Nếu sai đường dẫn hoặc thiếu quyền thực thi
                        eprintln!("[ERROR] Khong the khoi dong lai '{exe_path}': {e}");
                        // In chi tiết lỗi
                    }
                }
            }
        }

        thread::sleep(Duration::from_secs(2)); // Nghỉ 2 giây trước chu kỳ kiểm tra tiếp theo
    }
}

fn main() {
    let args: Vec<String> = env::args().collect(); // Thu thập toàn bộ tham số dòng lệnh

    match args.get(1).map(String::as_str) {
        // Phân nhánh theo lệnh chính `list` hoặc `watch`
        None | Some("list") => {
            // Lệnh liệt kê tiến trình đang chạy
            let filter = args.get(2).map(String::as_str); // Lấy từ khóa lọc tùy chọn ở tham số thứ 2
            list_processes(filter); // Gọi hàm in danh sách tiến trình
        }
        Some("watch") => {
            // Lệnh giám sát và tự khởi động lại ứng dụng
            let (Some(name), Some(exe)) = (args.get(2), args.get(3)) else {
                // Kiểm tra đủ 2 tham số bắt buộc
                eprintln!("Cach dung: cargo run -- watch <ten_process> <duong_dan_exe>"); // In cú pháp đúng nếu thiếu
                return; // Thoát sớm
            };
            watch_process(name, exe); // Bắt đầu vòng lặp giám sát
        }
        Some(other) => {
            // Trường hợp nhập sai tên lệnh
            eprintln!("Lenh khong hop le: '{other}'."); // Thông báo lệnh không hỗ trợ
            eprintln!("Cach dung:"); // In hướng dẫn sử dụng
            eprintln!("  cargo run -- list [tu_khoa]"); // Cú pháp lệnh list
            eprintln!("  cargo run -- watch <ten_process> <duong_dan_exe>"); // Cú pháp lệnh watch
        }
    }
}

// 4. Chạy và kiểm tra
// # 1. Xem top tiến trình đang chạy hoặc lọc riêng notepad
// cargo run -- list
// cargo run -- list notepad

// # 2. Chạy watchdog giám sát Notepad (nếu chưa mở nó sẽ tự bật; nếu bạn bấm X tắt Notepad, sau 2 giây nó tự mở lại)
// cargo run -- watch notepad.exe notepad.exe

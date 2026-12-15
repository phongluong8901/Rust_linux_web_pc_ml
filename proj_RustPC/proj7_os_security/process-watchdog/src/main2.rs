// Sang Bước 2 của process-watchdog: tích hợp trực tiếp Win32 API (OpenProcess, TerminateProcess, CloseHandle) để cưỡng chế tắt tiến trình nếu ngốn vượt ngưỡng RAM (MB) hoặc CPU (%) cho phép, tự động khởi động lại và ghi nhật ký sự cố ra file watchdog.log.

use std::env;
use std::fs::OpenOptions; // [M] Mở file watchdog.log ở chế độ ghi nối tiếp (append)
use std::io::Write; // [M] Ghi từng dòng log xuống đĩa
use std::process::{Child, Command};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH}; // [M] Lấy timestamp gắn vào từng dòng log
use sysinfo::{ProcessesToUpdate, System};
use windows::Win32::Foundation::CloseHandle; // [M] Đóng HANDLE tiến trình sau khi thao tác xong
use windows::Win32::System::Threading::{OpenProcess, TerminateProcess, PROCESS_TERMINATE}; // [M] Cưỡng chế kết thúc tiến trình qua Win32 API

const LOG_FILE: &str = "watchdog.log"; // [M] Tên file nhật ký lưu các sự kiện crash, kill và khởi động lại

fn normalize_proc_name(name: &str) -> String {
    let lower = name.trim().to_ascii_lowercase();
    lower.strip_suffix(".exe").unwrap_or(&lower).to_string()
}

// [M] In thông báo ra màn hình đồng thời ghi lưu vết kèm timestamp vào `watchdog.log`
fn log_event(msg: &str) {
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let line = format!("[{ts}] {msg}");
    println!("{line}");
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(LOG_FILE) {
        let _ = writeln!(f, "{line}");
    }
}

// [M] Mở handle tiến trình bằng Win32 API với quyền PROCESS_TERMINATE và cưỡng chế tắt
fn kill_process_win32(pid: u32) -> Result<(), String> {
    unsafe {
        let handle = OpenProcess(PROCESS_TERMINATE, false, pid)
            .map_err(|e| format!("OpenProcess PID {pid} that bai: {e}"))?;
        let term_res = TerminateProcess(handle, 1)
            .map_err(|e| format!("TerminateProcess PID {pid} that bai: {e}"));
        let _ = CloseHandle(handle); // [M] Luôn đóng handle kể cả khi TerminateProcess lỗi
        term_res
    }
}

// [M] Tách riêng logic gọi Command::new(exe_path).spawn() và ghi log kết quả
fn spawn_target(exe_path: &str, restart_count: u32) -> Option<Child> {
    match Command::new(exe_path).spawn() {
        Ok(child) => {
            log_event(&format!(
                "[RECOVERED] Da khoi dong lai '{exe_path}' lan #{restart_count} (Child PID: {})",
                child.id()
            ));
            Some(child)
        }
        Err(e) => {
            log_event(&format!(
                "[ERROR] Khong the khoi dong lai '{exe_path}': {e}"
            ));
            None
        }
    }
}

fn list_processes(filter: Option<&str>) {
    let mut sys = System::new();
    sys.refresh_processes(ProcessesToUpdate::All, true);
    thread::sleep(Duration::from_millis(300));
    sys.refresh_processes(ProcessesToUpdate::All, true);

    let kw = filter.map(|s| s.to_ascii_lowercase());
    let mut rows: Vec<(u32, String, f64, f32)> = Vec::new();

    for (pid, proc_info) in sys.processes() {
        let name = proc_info.name().to_string_lossy().into_owned();
        if let Some(ref k) = kw {
            if !name.to_ascii_lowercase().contains(k) {
                continue;
            }
        }
        let ram_mb = proc_info.memory() as f64 / (1024.0 * 1024.0);
        let cpu = proc_info.cpu_usage();
        rows.push((pid.as_u32(), name, ram_mb, cpu));
    }

    rows.sort_by(|a, b| b.2.total_cmp(&a.2));

    println!("Tim thay {} tien trinh:\n", rows.len());
    println!(
        "{:<8} | {:<28} | {:>10} | {:>7}",
        "PID", "Ten tien trinh", "RAM (MB)", "CPU (%)"
    );
    println!("{}", "-".repeat(62));

    for (pid, name, ram_mb, cpu) in rows.into_iter().take(25) {
        let short_name: String = name.chars().take(28).collect();
        println!(
            "{:<8} | {:<28} | {:>10.1} | {:>6.1}%",
            pid, short_name, ram_mb, cpu
        );
    }
}

fn watch_process(
    target_name: &str,
    exe_path: &str,
    max_ram_mb: Option<f64>, // [M] Ngưỡng RAM tối đa (MB) cho phép trước khi cưỡng chế tắt
    max_cpu_pct: Option<f32>, // [M] Ngưỡng CPU tối đa (%) cho phép trước khi cưỡng chế tắt
) {
    let target_norm = normalize_proc_name(target_name);
    let mut sys = System::new();
    let mut restart_count = 0_u32;
    let mut last_child: Option<Child> = None;

    sys.refresh_processes(ProcessesToUpdate::All, true); // [M] Làm mới lần đầu để có mốc tính CPU% chính xác
    thread::sleep(Duration::from_millis(300)); // [M]

    log_event(&format!(
        "[START] Giam sat '{target_name}' | exe='{exe_path}' | max_ram={:?} MB | max_cpu={:?}%",
        max_ram_mb, max_cpu_pct
    ));
    println!("[WATCHDOG] Nhan Ctrl+C de dung giam sat.\n");

    loop {
        if let Some(ref mut child) = last_child {
            let _ = child.try_wait();
        }

        sys.refresh_processes(ProcessesToUpdate::All, true);

        let found = sys
            .processes()
            .iter()
            .find(|(_, p)| normalize_proc_name(&p.name().to_string_lossy()) == target_norm);

        match found {
            Some((pid, proc_info)) => {
                let pid_u32 = pid.as_u32(); // [M]
                let proc_name = proc_info.name().to_string_lossy().into_owned(); // [M]
                let ram_mb = proc_info.memory() as f64 / (1024.0 * 1024.0);
                let cpu = proc_info.cpu_usage();

                let ram_over = max_ram_mb.map(|limit| ram_mb > limit).unwrap_or(false); // [M] Kiểm tra vượt ngưỡng RAM
                let cpu_over = max_cpu_pct.map(|limit| cpu > limit).unwrap_or(false); // [M] Kiểm tra vượt ngưỡng CPU

                if ram_over || cpu_over {
                    // [M] Cưỡng chế tắt bằng Win32 API nếu vượt giới hạn tài nguyên
                    log_event(&format!(
                        "[KILL] {proc_name} (PID {pid_u32}) vuot nguong (RAM: {ram_mb:.1} MB, CPU: {cpu:.1}%) -> Cuong che tat..."
                    ));
                    match kill_process_win32(pid_u32) {
                        Ok(()) => {
                            thread::sleep(Duration::from_millis(300)); // [M] Chờ OS thu hồi tài nguyên trước khi bật lại
                            restart_count += 1;
                            last_child = spawn_target(exe_path, restart_count);
                        }
                        Err(e) => log_event(&format!("[ERROR] {e}")),
                    }
                } else {
                    println!(
                        "[OK] {proc_name} (PID {pid_u32}) | RAM: {ram_mb:.1} MB | CPU: {cpu:.1}% | Restarts: {restart_count}"
                    );
                }
            }
            None => {
                restart_count += 1;
                log_event(&format!(
                    "[ALERT] Phat hien '{target_name}' da tat/crash! Dang khoi dong lai (lan #{restart_count})..."
                ));
                last_child = spawn_target(exe_path, restart_count); // [M]
            }
        }

        thread::sleep(Duration::from_secs(2));
    }
}

fn main() {
    let args: Vec<String> = env::args().collect();

    match args.get(1).map(String::as_str) {
        None | Some("list") => {
            let filter = args.get(2).map(String::as_str);
            list_processes(filter);
        }
        Some("watch") => {
            let (Some(name), Some(exe)) = (args.get(2), args.get(3)) else {
                eprintln!("Cach dung: cargo run -- watch <ten_process> <duong_dan_exe> [max_ram_mb] [max_cpu_pct]"); // [M]
                return;
            };
            let max_ram = args
                .get(4)
                .and_then(|s| s.parse::<f64>().ok())
                .filter(|&v| v > 0.0); // [M] Truyền 0 để bỏ qua giới hạn RAM
            let max_cpu = args
                .get(5)
                .and_then(|s| s.parse::<f32>().ok())
                .filter(|&v| v > 0.0); // [M] Truyền 0 để bỏ qua giới hạn CPU
            watch_process(name, exe, max_ram, max_cpu); // [M]
        }
        Some(other) => {
            eprintln!("Lenh khong hop le: '{other}'.");
            eprintln!("Cach dung:");
            eprintln!("  cargo run -- list [tu_khoa]");
            eprintln!(
                "  cargo run -- watch <ten_process> <duong_dan_exe> [max_ram_mb] [max_cpu_pct]"
            ); // [M]
        }
    }
}

// 3. Chạy và kiểm tra
// # Đặt ngưỡng RAM cực thấp (vd: 5 MB) cho Notepad để kiểm tra Win32 TerminateProcess tự tắt + bật lại
// cargo run -- watch notepad.exe notepad.exe 5 0

// # Bấm Ctrl+C sau 1-2 lần restart rồi xem file log đã được ghi lại
// Get-Content watchdog.log

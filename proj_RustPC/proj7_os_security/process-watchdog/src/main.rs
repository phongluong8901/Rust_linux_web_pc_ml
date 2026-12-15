// Sang Bước 3 (bước cuối của process-watchdog): thêm tính năng nạp danh sách nhiều ứng dụng giám sát đồng thời từ file cấu hình watchdog.json (serde + serde_json), hỗ trợ cấu hình riêng ngưỡng RAM/CPU, tham số khởi chạy và trạng thái bật/tắt từng app.

use serde::{Deserialize, Serialize}; // [M] Đọc/ghi cấu hình danh sách ứng dụng từ file JSON
use std::env;
use std::fs::{self, OpenOptions}; // [M] Thêm fs để đọc và tạo file cấu hình watchdog.json
use std::io::Write;
use std::path::Path; // [M] Kiểm tra file cấu hình đã tồn tại hay chưa
use std::process::{Child, Command};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use sysinfo::{ProcessesToUpdate, System};
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Threading::{OpenProcess, TerminateProcess, PROCESS_TERMINATE};

const LOG_FILE: &str = "watchdog.log";
const DEFAULT_CONFIG: &str = "watchdog.json"; // [M] Tên file cấu hình mặc định

fn default_true() -> bool {
    // [M] Mặc định bật giám sát nếu trường `enabled` không ghi trong JSON
    true
}

fn default_poll_secs() -> u64 {
    // [M] Chu kỳ quét mặc định 2 giây nếu không khai báo trong JSON
    2
}

#[derive(Serialize, Deserialize, Clone)] // [M] Cấu hình riêng cho từng ứng dụng cần giám sát
struct AppTarget {
    name: String,     // [M] Tên tiến trình để so khớp (vd: "notepad.exe")
    exe_path: String, // [M] Đường dẫn file thực thi khi cần khởi động lại
    #[serde(default)]
    args: Vec<String>, // [M] Danh sách tham số dòng lệnh truyền kèm khi mở lại app
    #[serde(default)]
    max_ram_mb: Option<f64>, // [M] Ngưỡng RAM tối đa (MB), null = không giới hạn
    #[serde(default)]
    max_cpu_pct: Option<f32>, // [M] Ngưỡng CPU tối đa (%), null = không giới hạn
    #[serde(default = "default_true")]
    enabled: bool, // [M] Bật/tắt giám sát riêng từng app mà không cần xóa khỏi JSON
}

#[derive(Serialize, Deserialize)] // [M] Cấu trúc file watchdog.json tổng
struct WatchdogConfig {
    #[serde(default = "default_poll_secs")]
    poll_interval_secs: u64, // [M] Thời gian nghỉ giữa các lần quét hệ thống (giây)
    apps: Vec<AppTarget>, // [M] Danh sách ứng dụng giám sát đồng thời
}

struct AppRuntimeState {
    // [M] Trạng thái hoạt động riêng của từng app trong vòng lặp
    spec: AppTarget,
    restart_count: u32,
    last_child: Option<Child>,
}

fn normalize_proc_name(name: &str) -> String {
    let lower = name.trim().to_ascii_lowercase();
    lower.strip_suffix(".exe").unwrap_or(&lower).to_string()
}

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

fn kill_process_win32(pid: u32) -> Result<(), String> {
    unsafe {
        let handle = OpenProcess(PROCESS_TERMINATE, false, pid)
            .map_err(|e| format!("OpenProcess PID {pid} that bai: {e}"))?;
        let term_res = TerminateProcess(handle, 1)
            .map_err(|e| format!("TerminateProcess PID {pid} that bai: {e}"));
        let _ = CloseHandle(handle);
        term_res
    }
}

fn spawn_target(exe_path: &str, args: &[String], restart_count: u32) -> Option<Child> {
    // [M] Truyền thêm `args` khi khởi động lại
    match Command::new(exe_path).args(args).spawn() {
        // [M]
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

// [M] Vòng lặp hợp nhất giám sát đồng thời 1 hoặc nhiều ứng dụng trong danh sách `targets`
fn run_watchdog_loop(targets: Vec<AppTarget>, poll_secs: u64) {
    let mut states: Vec<AppRuntimeState> = targets
        .into_iter()
        .map(|spec| AppRuntimeState {
            spec,
            restart_count: 0,
            last_child: None,
        })
        .collect();

    let mut sys = System::new();
    sys.refresh_processes(ProcessesToUpdate::All, true);
    thread::sleep(Duration::from_millis(300));

    for s in &states {
        log_event(&format!(
            "[START] Giam sat '{}' | exe='{}' | max_ram={:?} MB | max_cpu={:?}%",
            s.spec.name, s.spec.exe_path, s.spec.max_ram_mb, s.spec.max_cpu_pct
        ));
    }
    println!(
        "[WATCHDOG] Dang theo doi {} ung dung (chu ky {poll_secs}s). Nhan Ctrl+C de dung.\n",
        states.len()
    );

    loop {
        sys.refresh_processes(ProcessesToUpdate::All, true);

        for state in &mut states {
            // [M] Duyệt kiểm tra lần lượt từng app trong danh sách cấu hình
            if let Some(ref mut child) = state.last_child {
                let _ = child.try_wait();
            }

            let target_norm = normalize_proc_name(&state.spec.name);
            let found = sys
                .processes()
                .iter()
                .find(|(_, p)| normalize_proc_name(&p.name().to_string_lossy()) == target_norm);

            match found {
                Some((pid, proc_info)) => {
                    let pid_u32 = pid.as_u32();
                    let proc_name = proc_info.name().to_string_lossy().into_owned();
                    let ram_mb = proc_info.memory() as f64 / (1024.0 * 1024.0);
                    let cpu = proc_info.cpu_usage();

                    let ram_over = state
                        .spec
                        .max_ram_mb
                        .map(|limit| ram_mb > limit)
                        .unwrap_or(false);
                    let cpu_over = state
                        .spec
                        .max_cpu_pct
                        .map(|limit| cpu > limit)
                        .unwrap_or(false);

                    if ram_over || cpu_over {
                        log_event(&format!(
                            "[KILL] {proc_name} (PID {pid_u32}) vuot nguong (RAM: {ram_mb:.1} MB, CPU: {cpu:.1}%) -> Cuong che tat..."
                        ));
                        match kill_process_win32(pid_u32) {
                            Ok(()) => {
                                thread::sleep(Duration::from_millis(300));
                                state.restart_count += 1;
                                state.last_child = spawn_target(
                                    &state.spec.exe_path,
                                    &state.spec.args,
                                    state.restart_count,
                                );
                            }
                            Err(e) => log_event(&format!("[ERROR] {e}")),
                        }
                    } else {
                        println!(
                            "[OK] {proc_name} (PID {pid_u32}) | RAM: {ram_mb:.1} MB | CPU: {cpu:.1}% | Restarts: {}",
                            state.restart_count
                        );
                    }
                }
                None => {
                    state.restart_count += 1;
                    log_event(&format!(
                        "[ALERT] Phat hien '{}' da tat/crash! Dang khoi dong lai (lan #{})...",
                        state.spec.name, state.restart_count
                    ));
                    state.last_child =
                        spawn_target(&state.spec.exe_path, &state.spec.args, state.restart_count);
                }
            }
        }

        thread::sleep(Duration::from_secs(poll_secs));
    }
}

// [M] Tạo file cấu hình mẫu watchdog.json để người dùng chỉnh sửa nhanh
fn init_sample_config(path: &str) -> Result<(), Box<dyn std::error::Error>> {
    if Path::new(path).exists() {
        return Err(
            format!("File '{path}' da ton tai! Hay xoa hoac doi ten truoc khi tao moi.").into(),
        );
    }
    let sample = WatchdogConfig {
        poll_interval_secs: 2,
        apps: vec![
            AppTarget {
                name: "notepad.exe".into(),
                exe_path: "notepad.exe".into(),
                args: vec![],
                max_ram_mb: Some(150.0),
                max_cpu_pct: Some(80.0),
                enabled: true,
            },
            AppTarget {
                name: "mspaint.exe".into(),
                exe_path: "mspaint.exe".into(),
                args: vec![],
                max_ram_mb: Some(300.0),
                max_cpu_pct: None,
                enabled: false,
            },
        ],
    };
    let json = serde_json::to_string_pretty(&sample)?;
    fs::write(path, json)?;
    println!("[OK] Da tao file cau hinh mau: {path}");
    Ok(())
}

// [M] Nạp danh sách app từ file JSON và khởi chạy vòng lặp giám sát đa ứng dụng
fn load_and_run_config(path: &str) -> Result<(), Box<dyn std::error::Error>> {
    let raw = fs::read_to_string(path)
        .map_err(|e| format!("Khong doc duoc file cau hinh '{path}': {e}"))?;
    let cfg: WatchdogConfig =
        serde_json::from_str(&raw).map_err(|e| format!("Loi cu phap JSON trong '{path}': {e}"))?;

    let active_apps: Vec<AppTarget> = cfg.apps.into_iter().filter(|a| a.enabled).collect();
    if active_apps.is_empty() {
        return Err(format!("Khong co ung dung nao bat `enabled: true` trong '{path}'!").into());
    }

    run_watchdog_loop(active_apps, cfg.poll_interval_secs.max(1));
    Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // [M] Trả về Result để báo lỗi đọc/ghi JSON gọn gàng
    let args: Vec<String> = env::args().collect();

    match args.get(1).map(String::as_str) {
        None | Some("list") => {
            let filter = args.get(2).map(String::as_str);
            list_processes(filter);
        }
        Some("watch") => {
            let (Some(name), Some(exe)) = (args.get(2), args.get(3)) else {
                eprintln!("Cach dung: cargo run -- watch <ten_process> <duong_dan_exe> [max_ram_mb] [max_cpu_pct]");
                return Ok(());
            };
            let max_ram = args
                .get(4)
                .and_then(|s| s.parse::<f64>().ok())
                .filter(|&v| v > 0.0);
            let max_cpu = args
                .get(5)
                .and_then(|s| s.parse::<f32>().ok())
                .filter(|&v| v > 0.0);
            let single = AppTarget {
                // [M] Gói 1 app từ CLI vào cùng hàm run_watchdog_loop
                name: name.clone(),
                exe_path: exe.clone(),
                args: vec![],
                max_ram_mb: max_ram,
                max_cpu_pct: max_cpu,
                enabled: true,
            };
            run_watchdog_loop(vec![single], 2);
        }
        Some("init") => {
            // [M] Sinh file watchdog.json mẫu
            let path = args.get(2).map(String::as_str).unwrap_or(DEFAULT_CONFIG);
            init_sample_config(path)?;
        }
        Some("config") => {
            // [M] Chạy giám sát nhiều ứng dụng theo file JSON
            let path = args.get(2).map(String::as_str).unwrap_or(DEFAULT_CONFIG);
            load_and_run_config(path)?;
        }
        Some(other) => {
            eprintln!("Lenh khong hop le: '{other}'.");
            eprintln!("Cach dung:");
            eprintln!("  cargo run -- list [tu_khoa]");
            eprintln!(
                "  cargo run -- watch <ten_process> <duong_dan_exe> [max_ram_mb] [max_cpu_pct]"
            );
            eprintln!("  cargo run -- init [watchdog.json]"); // [M]
            eprintln!("  cargo run -- config [watchdog.json]"); // [M]
        }
    }

    Ok(())
}

// 3. Chạy và kiểm tra
// # 1. Tạo file cấu hình mẫu watchdog.json
// cargo run -- init
// Get-Content watchdog.json

// # 2. Chạy giám sát toàn bộ danh sách ứng dụng bật `enabled: true` trong watchdog.json
// cargo run -- config watchdog.json
// Mở watchdog.json, đổi "enabled": true cho mspaint.exe để thấy process-watchdog giám sát và tự khởi động lại đồng thời cả Notepad lẫn Paint khi một trong hai bị tắt.

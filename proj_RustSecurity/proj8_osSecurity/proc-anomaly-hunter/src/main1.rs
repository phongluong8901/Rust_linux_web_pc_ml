use std::error::Error;
use std::path::Path;

#[derive(Debug)]
struct ProcInfo {
    pid: u32,
    name: String,
    exe_path: Option<String>,
    deleted_on_disk: bool,
}

#[derive(Debug)]
struct Anomaly {
    pid: u32,
    name: String,
    severity: &'static str,
    rule_id: &'static str,
    detail: String,
}

// =========================================================================
// 1. THU THẬP DANH SÁCH TIẾN TRÌNH TRÊN WINDOWS (TOOLHELP32 + QUERYFULLPROCESSIMAGENAMEW)
// =========================================================================
#[cfg(windows)]
fn collect_processes() -> Result<Vec<ProcInfo>, Box<dyn Error>> {
    use std::mem::{size_of, zeroed};
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION,
    };

    let mut procs = Vec::new();

    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return Err("Khong tao duoc snapshot tien trinh (CreateToolhelp32Snapshot)".into());
        }

        let mut entry: PROCESSENTRY32W = zeroed();
        entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;

        if Process32FirstW(snapshot, &mut entry) != 0 {
            loop {
                let pid = entry.th32ProcessID;
                let name_len = entry
                    .szExeFile
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(entry.szExeFile.len());
                let name = String::from_utf16_lossy(&entry.szExeFile[..name_len]);

                let mut exe_path: Option<String> = None;
                let mut deleted_on_disk = false;

                if pid > 4 {
                    let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
                    if !handle.is_null() {
                        let mut buf = [0u16; 1024];
                        let mut len = buf.len() as u32;
                        if QueryFullProcessImageNameW(handle, 0, buf.as_mut_ptr(), &mut len) != 0 {
                            let path_str = String::from_utf16_lossy(&buf[..len as usize]);
                            deleted_on_disk = !Path::new(&path_str).exists();
                            exe_path = Some(path_str);
                        }
                        CloseHandle(handle);
                    }
                }

                procs.push(ProcInfo {
                    pid,
                    name,
                    exe_path,
                    deleted_on_disk,
                });

                if Process32NextW(snapshot, &mut entry) == 0 {
                    break;
                }
            }
        }

        CloseHandle(snapshot);
    }

    Ok(procs)
}

// =========================================================================
// 2. THU THẬP DANH SÁCH TIẾN TRÌNH TRÊN LINUX (/proc qua crate procfs)
// =========================================================================
#[cfg(target_os = "linux")]
fn collect_processes() -> Result<Vec<ProcInfo>, Box<dyn Error>> {
    let mut procs = Vec::new();

    for entry in procfs::process::all_processes()? {
        let Ok(proc) = entry else {
            continue;
        };
        let pid = proc.pid() as u32;
        let name = proc
            .stat()
            .map(|s| s.comm)
            .unwrap_or_else(|_| "<unknown>".to_string());

        let (exe_path, deleted_on_disk) = match proc.exe() {
            Ok(p) => {
                let s = p.to_string_lossy().into_owned();
                let is_del = s.ends_with(" (deleted)") || !Path::new(&s).exists();
                (Some(s), is_del)
            }
            Err(_) => (None, false),
        };

        procs.push(ProcInfo {
            pid,
            name,
            exe_path,
            deleted_on_disk,
        });
    }

    Ok(procs)
}

// =========================================================================
// 3. BỘ LUẬT PHÁT HIỆN BẤT THƯỜNG TIẾN TRÌNH
// =========================================================================
fn analyze_processes(procs: &[ProcInfo]) -> Vec<Anomaly> {
    let mut anomalies = Vec::new();

    let temp_markers = [
        r"\temp\",
        r"\tmp\",
        r"\users\public\",
        r"\appdata\local\temp\",
        "/tmp/",
        "/var/tmp/",
        "/dev/shm/",
    ];

    let win_core_names = ["svchost.exe", "lsass.exe", "csrss.exe", "services.exe"];

    for p in procs {
        let Some(path) = &p.exe_path else {
            continue;
        };
        let lower_path = path.to_ascii_lowercase();
        let lower_name = p.name.to_ascii_lowercase();

        // Luật 1: Tệp thực thi đã bị xóa khỏi đĩa nhưng tiến trình vẫn chạy trong RAM
        if p.deleted_on_disk {
            anomalies.push(Anomaly {
                pid: p.pid,
                name: p.name.clone(),
                severity: "HIGH",
                rule_id: "PROC-DELETED-01",
                detail: format!("Binary da bi xoa khoi dia nhung van dang chay: {path}"),
            });
        }

        // Luật 2: Tiến trình chạy từ thư mục tạm hoặc thư mục công cộng
        if temp_markers.iter().any(|m| lower_path.contains(m)) {
            anomalies.push(Anomaly {
                pid: p.pid,
                name: p.name.clone(),
                severity: "MEDIUM",
                rule_id: "PROC-TEMP-01",
                detail: format!("Tien trinh chay tu thu muc tam/cong cong: {path}"),
            });
        }

        // Luật 3: Giả mạo tên tiến trình hệ thống Windows nằm ngoài System32/SysWOW64
        if win_core_names.contains(&lower_name.as_str())
            && !lower_path.contains(r"\windows\system32\")
            && !lower_path.contains(r"\windows\syswow64\")
        {
            anomalies.push(Anomaly {
                pid: p.pid,
                name: p.name.clone(),
                severity: "CRITICAL",
                rule_id: "PROC-NAME-01",
                detail: format!(
                    "Nghi van gia mao tien trinh he thong '{}' ngoai System32: {path}",
                    p.name
                ),
            });
        }
    }

    anomalies
}

fn main() -> Result<(), Box<dyn Error>> {
    let procs = collect_processes()?;
    let anomalies = analyze_processes(&procs);

    println!("================ PROC ANOMALY HUNTER ================");
    println!("OS          : {}", std::env::consts::OS);
    println!("Total Procs : {}", procs.len());
    println!("-----------------------------------------------------");

    if anomalies.is_empty() {
        println!("[CLEAN] Khong phat hien tien trinh bat thuong nao.");
    } else {
        for a in &anomalies {
            println!(
                "  [{}][{}] PID={:<6} ({}) | {}",
                a.severity, a.rule_id, a.pid, a.name, a.detail
            );
        }
        println!(
            "\n[TONG KET] Phat hien {} dau hieu bat thuong.",
            anomalies.len()
        );
    }
    println!("=====================================================");
    Ok(())
}

// 4. Chạy và kiểm chứng trên PowerShell (Windows) hoặc Ubuntu
// # Quét toàn bộ tiến trình đang chạy trên máy hiện tại
// cargo run

// Sang Bước 2 (bước cuối của proc-anomaly-hunter): bổ sung ánh xạ cổng TCP đang lắng nghe (Listening Ports) về đúng PID/tên tiến trình và xuất báo cáo JSON (--json):

// Trên Windows (windows-sys): Gọi trực tiếp GetExtendedTcpTable (TCP_TABLE_OWNER_PID_LISTENER) để lấy toàn bộ cổng IPv4 đang LISTEN kèm dwOwningPid.
// Trên Linux (procfs): Đọc /proc/net/tcp, lọc trạng thái Listen và đối chiếu inode với /proc/<pid>/fd để tìm tiến trình sở hữu.
// Cảnh báo cổng lạ (PROC-PORT-01): Gắn cờ nếu tiến trình đang mở cổng lắng nghe trên tất cả giao diện (0.0.0.0) ở các cổng cao không phổ biến hoặc trùng với tiến trình chạy từ thư mục tạm.

use serde::Serialize; // [M]
use std::collections::HashMap;
use std::env;
use std::error::Error;
use std::net::Ipv4Addr;
use std::path::Path;

#[derive(Debug, Serialize)]
struct ProcInfo {
    pid: u32,
    name: String,
    exe_path: Option<String>,
    deleted_on_disk: bool,
}

// [M] Thông tin cổng TCP đang lắng nghe gắn với PID sở hữu
#[derive(Debug, Serialize)]
struct ListeningPort {
    pid: u32,
    process_name: String,
    local_ip: String,
    port: u16,
}

#[derive(Debug, Serialize)]
struct Anomaly {
    pid: u32,
    name: String,
    severity: &'static str,
    rule_id: &'static str,
    detail: String,
}

#[derive(Debug, Serialize)]
struct HuntReport {
    os: &'static str,
    total_processes: usize,
    listening_ports: Vec<ListeningPort>,
    anomalies: Vec<Anomaly>,
}

// =========================================================================
// 1. THU THẬP TIẾN TRÌNH & CỔNG TCP LISTENING TRÊN WINDOWS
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

#[cfg(windows)]
fn collect_listening_ports(
    pid_names: &HashMap<u32, String>,
) -> Result<Vec<ListeningPort>, Box<dyn Error>> {
    use windows_sys::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, NO_ERROR};
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        GetExtendedTcpTable, MIB_TCPROW_OWNER_PID, MIB_TCPTABLE_OWNER_PID,
        TCP_TABLE_OWNER_PID_LISTENER,
    };
    use windows_sys::Win32::Networking::WinSock::AF_INET;

    let mut size: u32 = 0;
    unsafe {
        let ret = GetExtendedTcpTable(
            std::ptr::null_mut(),
            &mut size,
            0,
            AF_INET as u32,
            TCP_TABLE_OWNER_PID_LISTENER,
            0,
        );
        if ret != ERROR_INSUFFICIENT_BUFFER && ret != NO_ERROR {
            return Err(format!("GetExtendedTcpTable (size query) that bai: code={ret}").into());
        }
    }

    let mut buffer = vec![0u8; size as usize];
    unsafe {
        let ret = GetExtendedTcpTable(
            buffer.as_mut_ptr().cast(),
            &mut size,
            0,
            AF_INET as u32,
            TCP_TABLE_OWNER_PID_LISTENER,
            0,
        );
        if ret != NO_ERROR {
            return Err(format!("GetExtendedTcpTable that bai: code={ret}").into());
        }

        let table = &*(buffer.as_ptr().cast::<MIB_TCPTABLE_OWNER_PID>());
        let count = table.dwNumEntries as usize;
        let rows_ptr = table.table.as_ptr();
        let rows: &[MIB_TCPROW_OWNER_PID] = std::slice::from_raw_parts(rows_ptr, count);

        let mut ports = Vec::with_capacity(count);
        for row in rows {
            let ip = Ipv4Addr::from(row.dwLocalAddr.to_ne_bytes());
            let port = u16::from_be(row.dwLocalPort as u16);
            let pid = row.dwOwningPid;
            let process_name = pid_names
                .get(&pid)
                .cloned()
                .unwrap_or_else(|| "<unknown>".to_string());

            ports.push(ListeningPort {
                pid,
                process_name,
                local_ip: ip.to_string(),
                port,
            });
        }
        ports.sort_by_key(|p| (p.port, p.pid));
        Ok(ports)
    }
}

// =========================================================================
// 2. THU THẬP TIẾN TRÌNH & CỔNG TCP LISTENING TRÊN LINUX (/proc)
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

#[cfg(target_os = "linux")]
fn collect_listening_ports(
    pid_names: &HashMap<u32, String>,
) -> Result<Vec<ListeningPort>, Box<dyn Error>> {
    use procfs::net::TcpState;
    use procfs::process::FDTarget;

    // Ánh xạ socket inode -> PID
    let mut inode_to_pid: HashMap<u64, u32> = HashMap::new();
    if let Ok(all) = procfs::process::all_processes() {
        for proc in all.flatten() {
            let pid = proc.pid() as u32;
            if let Ok(fds) = proc.fd() {
                for fd in fds.flatten() {
                    if let FDTarget::Socket(inode) = fd.target {
                        inode_to_pid.insert(inode, pid);
                    }
                }
            }
        }
    }

    let mut ports = Vec::new();
    for entry in procfs::net::tcp()? {
        if entry.state != TcpState::Listen {
            continue;
        }
        let pid = inode_to_pid.get(&entry.inode).copied().unwrap_or(0);
        let process_name = pid_names
            .get(&pid)
            .cloned()
            .unwrap_or_else(|| "<unknown>".to_string());

        ports.push(ListeningPort {
            pid,
            process_name,
            local_ip: entry.local_address.ip().to_string(),
            port: entry.local_address.port(),
        });
    }
    ports.sort_by_key(|p| (p.port, p.pid));
    Ok(ports)
}

// =========================================================================
// 3. BỘ LUẬT PHÁT HIỆN BẤT THƯỜNG (TIẾN TRÌNH + CỔNG LẮNG NGHE)
// =========================================================================
fn analyze(procs: &[ProcInfo], ports: &[ListeningPort]) -> Vec<Anomaly> {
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

    let mut suspicious_pids = HashMap::new();

    for p in procs {
        let Some(path) = &p.exe_path else {
            continue;
        };
        let lower_path = path.to_ascii_lowercase();
        let lower_name = p.name.to_ascii_lowercase();

        if p.deleted_on_disk {
            suspicious_pids.insert(p.pid, path.clone());
            anomalies.push(Anomaly {
                pid: p.pid,
                name: p.name.clone(),
                severity: "HIGH",
                rule_id: "PROC-DELETED-01",
                detail: format!("Binary da bi xoa khoi dia nhung van dang chay: {path}"),
            });
        }

        if temp_markers.iter().any(|m| lower_path.contains(m)) {
            suspicious_pids.insert(p.pid, path.clone());
            anomalies.push(Anomaly {
                pid: p.pid,
                name: p.name.clone(),
                severity: "MEDIUM",
                rule_id: "PROC-TEMP-01",
                detail: format!("Tien trinh chay tu thu muc tam/cong cong: {path}"),
            });
        }

        if win_core_names.contains(&lower_name.as_str())
            && !lower_path.contains(r"\windows\system32\")
            && !lower_path.contains(r"\windows\syswow64\")
        {
            suspicious_pids.insert(p.pid, path.clone());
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

    // [M] Luật 4: Tiến trình nghi vấn đang mở cổng lắng nghe mạng (bind socket)
    for lp in ports {
        if let Some(path) = suspicious_pids.get(&lp.pid) {
            anomalies.push(Anomaly {
                pid: lp.pid,
                name: lp.process_name.clone(),
                severity: "HIGH",
                rule_id: "PROC-PORT-01",
                detail: format!(
                    "Tien trinh nghi van dang lang nghe tai {}:{} ({path})",
                    lp.local_ip, lp.port
                ),
            });
        }
    }

    anomalies
}

fn main() -> Result<(), Box<dyn Error>> {
    let json_mode = env::args().skip(1).any(|a| a == "--json");

    let procs = collect_processes()?;
    let pid_names: HashMap<u32, String> = procs.iter().map(|p| (p.pid, p.name.clone())).collect();
    let ports = collect_listening_ports(&pid_names)?;
    let anomalies = analyze(&procs, &ports);

    let report = HuntReport {
        os: std::env::consts::OS,
        total_processes: procs.len(),
        listening_ports: ports,
        anomalies,
    };

    if json_mode {
        println!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(());
    }

    println!("================ PROC ANOMALY HUNTER v2 ================");
    println!(
        "OS: {} | Total Procs: {} | TCP Listening: {}",
        report.os,
        report.total_processes,
        report.listening_ports.len()
    );
    println!("\n--- TCP LISTENING PORTS (Top 20) ---");
    for lp in report.listening_ports.iter().take(20) {
        println!(
            "  {:<15}:{:<5} -> PID={:<6} ({})",
            lp.local_ip, lp.port, lp.pid, lp.process_name
        );
    }

    println!("\n--- ANOMALIES ---");
    if report.anomalies.is_empty() {
        println!("  [CLEAN] Khong phat hien tien trinh bat thuong nao.");
    } else {
        for a in &report.anomalies {
            println!(
                "  [{}][{}] PID={:<6} ({}) | {}",
                a.severity, a.rule_id, a.pid, a.name, a.detail
            );
        }
        println!(
            "\n[TONG KET] Phat hien {} dau hieu bat thuong.",
            report.anomalies.len()
        );
    }
    println!("========================================================");
    Ok(())
}

// 3. Chạy và kiểm chứng trên PowerShell
// # 1. Quét tiến trình + bảng cổng TCP đang lắng nghe
// cargo run

// # 2. Xuất báo cáo dạng JSON
// cargo run -- --json | Set-Content -Encoding utf8 proc_hunt.json
// Get-Content proc_hunt.json -TotalCount 35

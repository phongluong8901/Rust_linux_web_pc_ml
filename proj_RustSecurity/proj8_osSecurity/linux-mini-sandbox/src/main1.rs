use landlock::{
    path_beneath_rules, Access, AccessFs, Ruleset, RulesetAttr, RulesetCreatedAttr, RulesetStatus,
    ABI,
};
use nix::sys::resource::{setrlimit, Resource};
use std::env;
use std::error::Error;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::Command;

// Các thư mục hệ thống tối thiểu cần quyền CHỈ ĐỌC để tiến trình con (ls, cat, python...) chạy được
const DEFAULT_RO_PATHS: &[&str] = &[
    "/usr",
    "/bin",
    "/sbin",
    "/lib",
    "/lib64",
    "/etc/ld.so.cache",
];

// =========================================================================
// 1. GIỚI HẠN TÀI NGUYÊN TIẾN TRÌNH (RLIMIT)
// =========================================================================
fn apply_rlimits(cpu_secs: u64, max_fsize_mb: u64) -> Result<(), Box<dyn Error>> {
    // Giới hạn thời gian CPU (giây) -> vượt quá kernel sẽ gửi SIGKILL
    setrlimit(Resource::RLIMIT_CPU, cpu_secs, cpu_secs)?;

    // Giới hạn kích thước tối đa mỗi file được tạo/ghi (MB -> bytes)
    let fsize_bytes = max_fsize_mb * 1024 * 1024;
    setrlimit(Resource::RLIMIT_FSIZE, fsize_bytes, fsize_bytes)?;

    // Giới hạn số file descriptor mở đồng thời (chống cạn kiệt FD)
    setrlimit(Resource::RLIMIT_NOFILE, 64, 64)?;

    Ok(())
}

// =========================================================================
// 2. CÔ LẬP HỆ THỐNG TỆP BẰNG LANDLOCK LSM (KERNEL >= 5.13)
// =========================================================================
fn apply_landlock(rw_dir: Option<&str>) -> Result<RulesetStatus, Box<dyn Error>> {
    // Dùng ABI V3 (crate landlock tự động fallback Best-Effort nếu kernel cũ hơn)
    let abi = ABI::V3;

    // Lọc các đường dẫn chỉ đọc thực sự tồn tại trên máy hiện tại
    let ro_paths: Vec<&str> = DEFAULT_RO_PATHS
        .iter()
        .copied()
        .filter(|p| Path::new(p).exists())
        .collect();

    let mut ruleset = Ruleset::default()
        .handle_access(AccessFs::from_all(abi))?
        .create()?
        .add_rules(path_beneath_rules(&ro_paths, AccessFs::from_read(abi)))?;

    // Cấp quyền đọc-ghi cho duy nhất thư mục sandbox được chỉ định (nếu có)
    if let Some(dir) = rw_dir {
        if !Path::new(dir).exists() {
            return Err(format!("Thu muc --rw '{dir}' khong ton tai!").into());
        }
        ruleset = ruleset.add_rules(path_beneath_rules(&[dir], AccessFs::from_all(abi)))?;
    }

    // Áp dụng quy tắc lên chính tiến trình hiện tại (tự động bật PR_SET_NO_NEW_PRIVS)
    let status = ruleset.restrict_self()?;
    Ok(status.ruleset)
}

fn print_usage() {
    println!("linux-mini-sandbox - Co lap tien trinh Linux (rlimit + Landlock LSM)");
    println!("Cach dung:");
    println!("  cargo run -- [--rw <thu_muc>] [--cpu <giay>] -- <lenh> [tham_so...]");
    println!("Vi du:");
    println!("  cargo run -- --rw ./sandbox_work -- /bin/ls -la ./sandbox_work");
    println!("  cargo run -- --rw ./sandbox_work -- /bin/cat /etc/passwd");
}

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() || args[0] == "--help" {
        print_usage();
        return Ok(());
    }

    let mut rw_dir: Option<String> = None;
    let mut cpu_secs: u64 = 10;
    let mut cmd_start: Option<usize> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--rw" => {
                i += 1;
                rw_dir = Some(args.get(i).ok_or("Thieu duong dan sau --rw")?.clone());
            }
            "--cpu" => {
                i += 1;
                cpu_secs = args
                    .get(i)
                    .ok_or("Thieu so giay sau --cpu")?
                    .parse::<u64>()?;
            }
            "--" => {
                cmd_start = Some(i + 1);
                break;
            }
            _ => {
                cmd_start = Some(i);
                break;
            }
        }
        i += 1;
    }

    let start = cmd_start.ok_or("Thieu lenh can chay trong sandbox")?;
    let cmd_slice = &args[start..];
    if cmd_slice.is_empty() {
        return Err("Thieu lenh can chay sau '--'".into());
    }

    // Bước 1: Áp dụng giới hạn tài nguyên (rlimit)
    apply_rlimits(cpu_secs, 16)?;

    // Bước 2: Áp dụng Landlock LSM khóa hệ thống tệp
    let status = apply_landlock(rw_dir.as_deref())?;
    eprintln!(
        "[SANDBOX] Landlock={status:?} | CPU<={cpu_secs}s | RW={}",
        rw_dir.as_deref().unwrap_or("(none)")
    );
    eprintln!("[SANDBOX] Exec: {:?}\n", cmd_slice);

    // Bước 3: Thay thế tiến trình hiện tại bằng lệnh đích (kế thừa toàn bộ giới hạn Landlock & rlimit)
    let err = Command::new(&cmd_slice[0]).args(&cmd_slice[1..]).exec();
    Err(format!("Loi exec '{}': {err}", cmd_slice[0]).into())
}

// 4. Chạy và kiểm chứng trên Ubuntu Linux
// # Tạo thư mục làm việc được phép đọc-ghi trong sandbox
// mkdir -p ./sandbox_work
// echo "du lieu hop le trong sandbox" > ./sandbox_work/note.txt

// # 1. Đọc file BÊN TRONG thư mục được cấp phép -> THÀNH CÔNG
// cargo run -- --rw ./sandbox_work -- /bin/cat ./sandbox_work/note.txt

// # 2. Thử đọc /etc/passwd (bên ngoài allowlist) -> BỊ KERNEL CHẶN (Permission denied!)
// cargo run -- --rw ./sandbox_work -- /bin/cat /etc/passwd

// # 3. Thử ghi file ra /tmp (không được cấp phép) -> BỊ KERNEL CHẶN (Permission denied!)
// cargo run -- --rw ./sandbox_work -- /bin/touch /tmp/escape_test

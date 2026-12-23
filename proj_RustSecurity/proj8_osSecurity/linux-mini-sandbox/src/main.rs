// bpf (seccompiler) để khóa chặt bề mặt tấn công kernel ngay trước khi gọi exec():

// Chặn mặc định các syscall nguy hiểm: Trả về lỗi EPERM (Operation not permitted) với ptrace (chống debug/inject tiến trình khác), mount / umount2, reboot, kexec_load, init_module.
// Cờ tùy chọn --no-net: Chặn luôn socket và connect ở tầng kernel để cô lập hoàn toàn mạng của tiến trình con.

use landlock::{
    path_beneath_rules, Access, AccessFs, Ruleset, RulesetAttr, RulesetCreatedAttr, RulesetStatus,
    ABI,
};
use nix::sys::resource::{setrlimit, Resource};
use seccompiler::{
    apply_filter, BpfProgram, SeccompAction, SeccompFilter, SeccompRule, TargetArch,
}; // [M]
use std::collections::BTreeMap; // [M]
use std::env;
use std::error::Error;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::Command;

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
    setrlimit(Resource::RLIMIT_CPU, cpu_secs, cpu_secs)?;
    let fsize_bytes = max_fsize_mb * 1024 * 1024;
    setrlimit(Resource::RLIMIT_FSIZE, fsize_bytes, fsize_bytes)?;
    setrlimit(Resource::RLIMIT_NOFILE, 64, 64)?;
    Ok(())
}

// =========================================================================
// 2. CÔ LẬP HỆ THỐNG TỆP BẰNG LANDLOCK LSM
// =========================================================================
fn apply_landlock(rw_dir: Option<&str>) -> Result<RulesetStatus, Box<dyn Error>> {
    let abi = ABI::V3;
    let ro_paths: Vec<&str> = DEFAULT_RO_PATHS
        .iter()
        .copied()
        .filter(|p| Path::new(p).exists())
        .collect();

    let mut ruleset = Ruleset::default()
        .handle_access(AccessFs::from_all(abi))?
        .create()?
        .add_rules(path_beneath_rules(&ro_paths, AccessFs::from_read(abi)))?;

    if let Some(dir) = rw_dir {
        if !Path::new(dir).exists() {
            return Err(format!("Thu muc --rw '{dir}' khong ton tai!").into());
        }
        ruleset = ruleset.add_rules(path_beneath_rules(&[dir], AccessFs::from_all(abi)))?;
    }

    let status = ruleset.restrict_self()?;
    Ok(status.ruleset)
}

// =========================================================================
// 3. [M] LỌC SYSCALL BẰNG SECCOMP-BPF (DENYLIST + TÙY CHỌN --no-net)
// =========================================================================
fn apply_seccomp(no_net: bool) -> Result<usize, Box<dyn Error>> {
    let mut rules: BTreeMap<i64, Vec<SeccompRule>> = BTreeMap::new();

    // Danh sách syscall nguy hiểm luôn bị chặn (trả về EPERM thay vì kill cứng để dễ debug)
    let mut blocked_syscalls: Vec<i64> = vec![
        libc::SYS_ptrace,
        libc::SYS_mount,
        libc::SYS_umount2,
        libc::SYS_reboot,
        libc::SYS_kexec_load,
        libc::SYS_init_module,
        libc::SYS_finit_module,
        libc::SYS_delete_module,
    ];

    // Nếu bật --no-net -> chặn tạo socket và kết nối mạng ra ngoài
    if no_net {
        blocked_syscalls.push(libc::SYS_socket);
        blocked_syscalls.push(libc::SYS_connect);
    }

    // Vec::new() nghĩa là khớp vô điều kiện mọi lời gọi của syscall đó
    for sys_nr in &blocked_syscalls {
        rules.insert(*sys_nr, Vec::new());
    }

    let arch: TargetArch = env::consts::ARCH.try_into().map_err(|e| {
        format!(
            "Kien truc '{}' chua duoc seccompiler ho tro: {e:?}",
            env::consts::ARCH
        )
    })?;

    // Mặc định cho phép (Allow), khớp luật thì trả về EPERM
    let filter = SeccompFilter::new(
        rules,
        SeccompAction::Allow,
        SeccompAction::Errno(libc::EPERM as u32),
        arch,
    )?;

    let bpf_prog: BpfProgram = filter.try_into()?;
    apply_filter(&bpf_prog)?;

    Ok(blocked_syscalls.len())
}

fn print_usage() {
    println!("linux-mini-sandbox v2 - Co lap tien trinh (rlimit + Landlock + seccomp-bpf)");
    println!("Cach dung:");
    println!("  cargo run -- [--rw <thu_muc>] [--cpu <giay>] [--no-net] -- <lenh> [tham_so...]");
    println!("Vi du:");
    println!("  cargo run -- --rw ./sandbox_work --no-net -- /usr/bin/curl -I https://example.com");
}

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() || args[0] == "--help" {
        print_usage();
        return Ok(());
    }

    let mut rw_dir: Option<String> = None;
    let mut cpu_secs: u64 = 10;
    let mut no_net = false; // [M]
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
            "--no-net" => {
                no_net = true;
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

    // Bước 1: Giới hạn tài nguyên (rlimit)
    apply_rlimits(cpu_secs, 16)?;

    // Bước 2: Khóa hệ thống tệp (Landlock LSM - đồng thời bật NO_NEW_PRIVS)
    let status = apply_landlock(rw_dir.as_deref())?;

    // Bước 3: [M] Nạp bộ lọc seccomp-bpf ngay trước khi exec()
    let blocked_count = apply_seccomp(no_net)?;

    eprintln!(
        "[SANDBOX] Landlock={status:?} | Seccomp={blocked_count} blocked | no_net={no_net} | CPU<={cpu_secs}s"
    );
    eprintln!("[SANDBOX] Exec: {:?}\n", cmd_slice);

    let err = Command::new(&cmd_slice[0]).args(&cmd_slice[1..]).exec();
    Err(format!("Loi exec '{}': {err}", cmd_slice[0]).into())
}

// 3. Chạy và kiểm chứng trên Ubuntu Linux
// # 1. Chạy lệnh đọc file bình thường kèm --no-net -> THÀNH CÔNG
// cargo run -- --rw ./sandbox_work --no-net -- /bin/cat ./sandbox_work/note.txt

// # 2. Thử mở kết nối mạng bằng curl hoặc python3 khi bật --no-net -> BỊ SECCOMP CHẶN (Operation not permitted)
// cargo run -- --rw ./sandbox_work --no-net -- /usr/bin/python3 -c "import socket; soc

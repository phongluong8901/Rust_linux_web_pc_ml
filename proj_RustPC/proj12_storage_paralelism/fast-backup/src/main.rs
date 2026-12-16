// Sang Project 3 (project cuối của Nhóm 12 — Storage & Parallelism): fast-backup (tar + zstd) — công cụ đóng gói và nén sao lưu thư mục dự án siêu nhanh bằng zstd đa luồng, tự động bỏ qua các thư mục rác build (target/, node_modules/, .git/, dist/).
// Lộ trình 3 bước cho fast-backup:
// Bước 1: Duyệt cây thư mục bằng walkdir (chặn không đi sâu vào target/, node_modules/, .git/ ngay từ đầu), đóng gói trực tiếp vào luồng tar và nén đa luồng bằng zstd ra file .tar.zst kèm timestamp.
// Bước 2: Bổ sung chế độ giải nén phục hồi (restore), tùy chọn mức nén (--level 1..19) và thống kê tốc độ nén (MB/s) cùng tỉ lệ tiết kiệm dung lượng.
// Bước 3: Tích hợp chế độ chạy định kỳ (--interval <phút>) kết hợp xoay vòng bản sao lưu (--keep <N>) tự động giữ lại N bản mới nhất và xóa bản cũ.

use chrono::Local;
use std::env;
use std::error::Error;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};
use walkdir::{DirEntry, WalkDir};

const IGNORED_DIRS: &[&str] = &[
    "target",
    "node_modules",
    ".git",
    "dist",
    "build",
    "__pycache__",
    ".venv",
];

fn is_ignored(entry: &DirEntry) -> bool {
    if !entry.file_type().is_dir() {
        return false;
    }
    entry
        .file_name()
        .to_str()
        .map(|name| IGNORED_DIRS.contains(&name))
        .unwrap_or(false)
}

fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.2} MB", b / MB)
    } else if b >= KB {
        format!("{:.2} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

// Đóng gói tar + nén zstd đa luồng 1 lần
fn run_backup_once(src_dir: &Path, out_dir: &Path, level: i32) -> Result<PathBuf, Box<dyn Error>> {
    if !src_dir.exists() {
        return Err(format!("Thu muc nguon khong ton tai: {}", src_dir.display()).into());
    }
    fs::create_dir_all(out_dir)?;

    let timestamp = Local::now().format("%Y%m%d_%H%M%S");
    let archive_path = out_dir.join(format!("backup_{timestamp}.tar.zst"));
    let started = Instant::now();

    let out_file = File::create(&archive_path)?;
    let mut zstd_encoder = zstd::stream::write::Encoder::new(out_file, level)?;
    let threads = std::thread::available_parallelism()
        .map(|n| n.get() as u32)
        .unwrap_or(4);
    zstd_encoder.multithread(threads)?;

    let mut tar_builder = tar::Builder::new(zstd_encoder);
    let mut file_count = 0_usize;
    let mut raw_bytes = 0_u64;
    let out_dir_canon = fs::canonicalize(out_dir).ok();

    let walker = WalkDir::new(src_dir)
        .into_iter()
        .filter_entry(|e| !is_ignored(e));

    for entry in walker.filter_map(Result::ok) {
        if !entry.file_type().is_file() {
            continue;
        }
        let path = entry.path();
        if let (Some(ref out_c), Ok(p_c)) = (&out_dir_canon, fs::canonicalize(path)) {
            if p_c.starts_with(out_c) {
                continue;
            }
        }

        let rel_path = path.strip_prefix(src_dir)?;
        if let Ok(meta) = entry.metadata() {
            raw_bytes += meta.len();
        }
        tar_builder.append_path_with_name(path, rel_path)?;
        file_count += 1;
    }

    tar_builder.finish()?;
    let zstd_encoder = tar_builder.into_inner()?;
    zstd_encoder.finish()?;

    let compressed_bytes = fs::metadata(&archive_path)?.len();
    let elapsed_s = started.elapsed().as_secs_f64();
    let ratio = if raw_bytes > 0 {
        (compressed_bytes as f64 / raw_bytes as f64) * 100.0
    } else {
        0.0
    };
    let speed_mb_s = if elapsed_s > 0.0 {
        (raw_bytes as f64 / (1024.0 * 1024.0)) / elapsed_s
    } else {
        0.0
    };

    println!(
        "[BACKUP] {} | {} file | {} -> {} ({:.1}%) | {:.1} ms ({:.1} MB/s, lv.{level}, {threads}T)",
        archive_path.display(),
        file_count,
        format_bytes(raw_bytes),
        format_bytes(compressed_bytes),
        ratio,
        elapsed_s * 1000.0,
        speed_mb_s
    );

    Ok(archive_path)
}

// [M] Xoay vòng bản sao lưu: chỉ giữ lại `keep` bản mới nhất, tự xóa các bản cũ hơn
fn rotate_backups(out_dir: &Path, keep: usize) -> Result<(), Box<dyn Error>> {
    if keep == 0 {
        return Ok(());
    }
    let mut archives: Vec<PathBuf> = fs::read_dir(out_dir)?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p.file_name()
                    .and_then(|n| n.to_str())
                    .map(|n| n.starts_with("backup_") && n.ends_with(".tar.zst"))
                    .unwrap_or(false)
        })
        .collect();

    // Tên file có dạng backup_YYYYMMDD_HHMMSS.tar.zst nên sort theo tên chính là sort theo thời gian
    archives.sort();

    if archives.len() > keep {
        let to_delete = archives.len() - keep;
        for old_file in &archives[..to_delete] {
            fs::remove_file(old_file)?;
            println!("[ROTATE] Da xoa ban cu -> {}", old_file.display());
        }
    }
    Ok(())
}

// [M] Giải nén phục hồi file .tar.zst ra thư mục đích
fn run_restore(archive_path: &Path, dest_dir: &Path) -> Result<(), Box<dyn Error>> {
    if !archive_path.exists() {
        return Err(format!("Khong tim thay file nen: {}", archive_path.display()).into());
    }
    fs::create_dir_all(dest_dir)?;

    let started = Instant::now();
    let file = File::open(archive_path)?;
    let decoder = zstd::stream::read::Decoder::new(file)?;
    let mut archive = tar::Archive::new(decoder);
    archive.unpack(dest_dir)?;

    println!(
        "[RESTORE] Da giai nen '{}' -> '{}' trong {:.1} ms",
        archive_path.display(),
        dest_dir.display(),
        started.elapsed().as_secs_f64() * 1000.0
    );
    Ok(())
}

fn print_usage() {
    println!("Cach dung:");
    println!("  1) Backup 1 lan / dinh ky:");
    println!("     cargo run --release -- backup <src_dir> <out_dir> [--level 3] [--keep 5] [--interval <phut> | --interval-sec <giay>]");
    println!("  2) Giai nen phuc hoi:");
    println!("     cargo run --release -- restore <file.tar.zst> <dest_dir>");
}

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = env::args().skip(1).collect();
    let mode = args.first().map(String::as_str).unwrap_or("");

    match mode {
        "backup" => {
            let src_dir = PathBuf::from(args.get(1).map(String::as_str).unwrap_or(".."));
            let out_dir = PathBuf::from(args.get(2).map(String::as_str).unwrap_or("backups"));

            let mut level: i32 = 3;
            let mut keep: usize = 0; // 0 = không giới hạn
            let mut interval_secs: Option<u64> = None;

            let mut i = 3;
            while i < args.len() {
                match args[i].as_str() {
                    "--level" => {
                        level = args
                            .get(i + 1)
                            .ok_or("Thieu gia tri sau --level")?
                            .parse::<i32>()?
                            .clamp(1, 19);
                        i += 2;
                    }
                    "--keep" => {
                        keep = args.get(i + 1).ok_or("Thieu gia tri sau --keep")?.parse()?;
                        i += 2;
                    }
                    "--interval" => {
                        let mins: u64 = args
                            .get(i + 1)
                            .ok_or("Thieu so phut sau --interval")?
                            .parse()?;
                        interval_secs = Some(mins.max(1) * 60);
                        i += 2;
                    }
                    "--interval-sec" => {
                        let secs: u64 = args
                            .get(i + 1)
                            .ok_or("Thieu so giay sau --interval-sec")?
                            .parse()?;
                        interval_secs = Some(secs.max(1));
                        i += 2;
                    }
                    other => return Err(format!("Co khong hop le: {other}").into()),
                }
            }

            // Chạy định kỳ nếu có --interval / --interval-sec, ngược lại chạy 1 lần
            if let Some(secs) = interval_secs {
                println!(
                    "[SCHED] Bat dau sao luu dinh ky moi {secs}s (giu toi da {} ban). Nhan Ctrl+C de dung.\n",
                    if keep == 0 { "vo han".to_string() } else { keep.to_string() }
                );
                loop {
                    if let Err(e) = run_backup_once(&src_dir, &out_dir, level) {
                        eprintln!("[ERROR] Backup that bai: {e}");
                    } else if let Err(e) = rotate_backups(&out_dir, keep) {
                        eprintln!("[ERROR] Xoay vong that bai: {e}");
                    }
                    thread::sleep(Duration::from_secs(secs));
                }
            } else {
                run_backup_once(&src_dir, &out_dir, level)?;
                rotate_backups(&out_dir, keep)?;
            }
        }
        "restore" => {
            let archive_path = PathBuf::from(
                args.get(1)
                    .ok_or("Thieu duong dan file .tar.zst sau lenh restore")?,
            );
            let dest_dir = PathBuf::from(args.get(2).map(String::as_str).unwrap_or("restored"));
            run_restore(&archive_path, &dest_dir)?;
        }
        _ => print_usage(),
    }

    Ok(())
}

// 2. Chạy và kiểm tra toàn bộ tính năng
// # 1. Test sao lưu định kỳ mỗi 3 giây, mức nén 6, chỉ giữ tối đa 2 bản mới nhất (để chạy ~10s rồi bấm Ctrl+C)
// cargo run --release -- backup .. backups --level 6 --keep 2 --interval-sec 3

// # 2. Kiểm tra thư mục backups -> chỉ còn đúng 2 file .tar.zst mới nhất
// Get-ChildItem backups

// # 3. Giải nén phục hồi bản mới nhất ra thư mục restored_test
// $latest = (Get-ChildItem backups\backup_*.tar.zst | Sort-Object Name | Select-Object -Last 1).FullName
// cargo run --release -- restore $latest restored_test

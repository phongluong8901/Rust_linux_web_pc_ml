// Sang Bước 2 của file-organizer: thêm chế độ chạy ngầm theo thời gian thực (--watch) bằng notify — hễ có file mới thả vào (hoặc trình duyệt tải xong đổi tên từ .crdownload sang file thật) là tự động phân loại ngay.

// Các điểm mới:

// Bỏ qua các file đang tải dở (.crdownload, .part, .tmp, .download).

// Tách hàm organize_single_file dùng chung cho cả quét 1 lần và chế độ --watch.

// Trên Windows, file vừa tạo có thể bị tiến trình khác khóa ghi trong vài trăm ms → thêm cơ chế thử lại ngắn (3 lần, mỗi lần đợi 300ms) để tránh lỗi Access Denied.

use notify::{event::ModifyKind, EventKind, RecursiveMode, Watcher}; // [M] Các kiểu sự kiện và bộ theo dõi thư mục của notify
use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc; // [M] Kênh nhận sự kiện file từ luồng của notify
use std::thread; // [M] Đợi ngắn khi file vừa tạo còn đang bị khóa trên Windows
use std::time::Duration;
use walkdir::WalkDir;

fn classify_file(path: &Path) -> &'static str {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_lowercase())
        .unwrap_or_default();

    match ext.as_str() {
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "bmp" | "ico" => "Images",
        "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "txt" | "md" | "csv" => "Docs",
        "zip" | "rar" | "7z" | "tar" | "gz" | "xz" => "Archives",
        "exe" | "msi" | "dmg" | "deb" | "rpm" | "appimage" => "Installers",
        "mp3" | "wav" | "flac" | "mp4" | "mkv" | "avi" | "mov" => "Media",
        "rs" | "py" | "js" | "ts" | "html" | "css" | "json" | "toml" | "yaml" | "yml" => "Code",
        _ => "Others",
    }
}

// [M] Bỏ qua các file đang tải dở của trình duyệt (Chrome, Firefox, Edge...) hoặc file tạm
fn is_temp_download(path: &Path) -> bool {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_lowercase())
        .unwrap_or_default();

    matches!(ext.as_str(), "crdownload" | "part" | "tmp" | "download")
}

fn unique_dest_path(dest_dir: &Path, file_name: &Path) -> PathBuf {
    let initial = dest_dir.join(file_name);
    if !initial.exists() {
        return initial;
    }

    let stem = file_name
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("file");
    let ext = file_name.extension().and_then(|e| e.to_str());

    let mut counter = 1_u32;
    loop {
        let candidate_name = match ext {
            Some(e) => format!("{stem} ({counter}).{e}"),
            None => format!("{stem} ({counter})"),
        };
        let candidate = dest_dir.join(candidate_name);
        if !candidate.exists() {
            return candidate;
        }
        counter += 1;
    }
}

// [M] Tách logic di chuyển 1 file để dùng chung cho cả quét 1 lần và chế độ --watch
fn organize_single_file(target_dir: &Path, src_path: &Path, dry_run: bool) -> io::Result<bool> {
    if !src_path.is_file() || is_temp_download(src_path) {
        return Ok(false);
    }

    let Some(file_name) = src_path.file_name() else {
        return Ok(false);
    };

    let category = classify_file(src_path);
    let dest_dir = target_dir.join(category);
    let dest_path = unique_dest_path(&dest_dir, Path::new(file_name));

    if dry_run {
        println!(
            "[DRY-RUN] {}  --->  {}/{}",
            file_name.to_string_lossy(),
            category,
            dest_path.file_name().unwrap_or_default().to_string_lossy()
        );
        return Ok(true);
    }

    fs::create_dir_all(&dest_dir)?;

    // [M] Thử lại tối đa 3 lần (cách nhau 300ms) nếu file vừa tạo còn đang bị tiến trình khác ghi
    let mut last_err = None;
    for attempt in 0..3 {
        match fs::rename(src_path, &dest_path) {
            Ok(()) => {
                println!(
                    "[MOVED]   {}  --->  {}/{}",
                    file_name.to_string_lossy(),
                    category,
                    dest_path.file_name().unwrap_or_default().to_string_lossy()
                );
                return Ok(true);
            }
            Err(e) => {
                last_err = Some(e);
                if attempt < 2 {
                    thread::sleep(Duration::from_millis(300));
                }
            }
        }
    }

    Err(last_err.unwrap())
}

fn organize_dir(target_dir: &Path, dry_run: bool) -> io::Result<()> {
    let mut moved_count = 0_usize;

    for entry in WalkDir::new(target_dir)
        .min_depth(1)
        .max_depth(1)
        .into_iter()
        .filter_map(Result::ok)
    {
        if organize_single_file(target_dir, entry.path(), dry_run)? {
            moved_count += 1;
        }
    }

    println!(
        "\nHoan tat ({}): {} file.",
        if dry_run {
            "che do xem truoc"
        } else {
            "da di chuyen"
        },
        moved_count
    );
    Ok(())
}

// [M] Chế độ chạy ngầm theo dõi thư mục theo thời gian thực bằng notify
fn watch_dir(target_dir: &Path, dry_run: bool) -> Result<(), Box<dyn std::error::Error>> {
    let (tx, rx) = mpsc::channel();
    let mut watcher = notify::recommended_watcher(move |res| {
        let _ = tx.send(res);
    })?;

    // NonRecursive: chỉ theo dõi tầng ngoài cùng, bỏ qua các sự kiện bên trong Images/, Docs/...
    watcher.watch(target_dir, RecursiveMode::NonRecursive)?;

    println!(
        "[WATCH] Dang theo doi '{}' (Bam Ctrl+C de dung)...",
        target_dir.display()
    );

    for res in rx {
        let Ok(event) = res else { continue };

        // Chỉ xử lý khi có file mới tạo (Create) hoặc vừa đổi tên xong (vd: .crdownload -> .pdf)
        let should_handle = matches!(
            event.kind,
            EventKind::Create(_) | EventKind::Modify(ModifyKind::Name(_))
        );
        if !should_handle {
            continue;
        }

        for path in event.paths {
            // Đợi 200ms cho hệ điều hành nhả khóa ghi file vừa tạo
            thread::sleep(Duration::from_millis(200));
            if path.exists() {
                if let Err(e) = organize_single_file(target_dir, &path, dry_run) {
                    eprintln!("[LOI] Khong di chuyen duoc '{}': {e}", path.display());
                }
            }
        }
    }

    Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = env::args().collect();

    let dry_run = args.iter().any(|a| a == "--dry-run");
    let watch_mode = args.iter().any(|a| a == "--watch"); // [M] Bật chế độ theo dõi thời gian thực

    let target = args
        .iter()
        .skip(1)
        .find(|a| !a.starts_with("--"))
        .map(PathBuf::from);

    let Some(target_dir) = target else {
        eprintln!("Cach dung: cargo run -- <duong_dan_thu_muc> [--dry-run] [--watch]");
        eprintln!("Vi du:     cargo run -- ./test_downloads --watch");
        return Ok(());
    };

    if !target_dir.is_dir() {
        eprintln!(
            "Loi: '{}' khong phai la thu muc hop le.",
            target_dir.display()
        );
        return Ok(());
    }

    // [M] Điều phối giữa chế độ theo dõi liên tục (--watch) và quét 1 lần
    if watch_mode {
        watch_dir(&target_dir, dry_run)?;
    } else {
        organize_dir(&target_dir, dry_run)?;
    }

    Ok(())
}

// 3. Chạy và kiểm tra
// Cửa sổ 1 — Bật chế độ theo dõi thời gian thực:

// PowerShell

// cargo run -- ./test_downloads --watch
// Cửa sổ 2 — Thử thả file mới và giả lập trình duyệt tải xong:

// PowerShell

// cd D:\A_Self_Proj\learn_os\proj_RustPC\proj1_monitor_manager\file-organizer

// # 1. Tạo file đang tải dở -> Watcher sẽ BỎ QUA
// New-Item test_downloads\video.mp4.crdownload | Out-Null

// # 2. Đổi tên như lúc Chrome tải xong -> Watcher lập tức đẩy vào Media/video.mp4
// Rename-Item test_downloads\video.mp4.crdownload video.mp4

// # 3. Thả thêm 1 file ảnh -> lập tức bay vào Images/
// New-Item test_downloads\screenshot.jpg | Out-Null

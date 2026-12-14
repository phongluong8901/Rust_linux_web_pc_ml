// Sang Bước 3 (bước cuối của file-organizer): đọc quy tắc phân loại từ file ngoài rules.json + ghi lịch sử di chuyển (.organizer_history.json) và hỗ trợ lệnh --undo để hoàn tác toàn bộ file về vị trí cũ.

// Các điểm mới:

// Tự động tạo file rules.json mặc định nếu chưa có — bạn có thể mở ra thêm/sửa đuôi file tùy ý mà không cần biên dịch lại code Rust.

// Mỗi lần di chuyển file thật, lưu cặp { from, to } vào <thu_muc>/.organizer_history.json (tự động bỏ qua file lịch sử này khi quét để không di chuyển nhầm nó vào Code/).

// Chạy thêm cờ --undo sẽ đọc lịch sử theo chiều ngược lại và trả các file về đúng vị trí ban đầu.

use notify::{event::ModifyKind, EventKind, RecursiveMode, Watcher};
use serde::{Deserialize, Serialize}; // [M] Serialize/Deserialize cho Rules và MoveRecord
use std::collections::HashMap; // [M] Lưu bảng ánh xạ Tên thư mục -> Danh sách đuôi file
use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;
use walkdir::WalkDir;

const RULES_FILE: &str = "rules.json"; // [M] File cấu hình quy tắc phân loại
const HISTORY_FILE: &str = ".organizer_history.json"; // [M] File lưu lịch sử di chuyển để undo

// [M] Cấu trúc file rules.json
#[derive(Debug, Serialize, Deserialize)]
struct Rules {
    default_category: String,
    categories: HashMap<String, Vec<String>>,
}

// [M] Bộ quy tắc mặc định (dùng để tự sinh rules.json lần đầu)
impl Default for Rules {
    fn default() -> Self {
        let mut categories = HashMap::new();
        categories.insert(
            "Images".into(),
            vec!["png", "jpg", "jpeg", "gif", "webp", "svg", "bmp", "ico"]
                .into_iter()
                .map(String::from)
                .collect(),
        );
        categories.insert(
            "Docs".into(),
            vec![
                "pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "txt", "md", "csv",
            ]
            .into_iter()
            .map(String::from)
            .collect(),
        );
        categories.insert(
            "Archives".into(),
            vec!["zip", "rar", "7z", "tar", "gz", "xz"]
                .into_iter()
                .map(String::from)
                .collect(),
        );
        categories.insert(
            "Installers".into(),
            vec!["exe", "msi", "dmg", "deb", "rpm", "appimage"]
                .into_iter()
                .map(String::from)
                .collect(),
        );
        categories.insert(
            "Media".into(),
            vec!["mp3", "wav", "flac", "mp4", "mkv", "avi", "mov"]
                .into_iter()
                .map(String::from)
                .collect(),
        );
        categories.insert(
            "Code".into(),
            vec![
                "rs", "py", "js", "ts", "html", "css", "json", "toml", "yaml", "yml",
            ]
            .into_iter()
            .map(String::from)
            .collect(),
        );

        Self {
            default_category: "Others".into(),
            categories,
        }
    }
}

// [M] Một bản ghi lịch sử di chuyển file
#[derive(Debug, Serialize, Deserialize)]
struct MoveRecord {
    from: PathBuf,
    to: PathBuf,
}

// [M] Đọc rules.json; nếu chưa tồn tại thì tự tạo file mẫu mặc định
fn load_or_init_rules() -> Result<Rules, Box<dyn std::error::Error>> {
    let path = Path::new(RULES_FILE);
    if path.exists() {
        let content = fs::read_to_string(path)?;
        let rules: Rules = serde_json::from_str(&content)?;
        return Ok(rules);
    }

    let rules = Rules::default();
    let json = serde_json::to_string_pretty(&rules)?;
    fs::write(path, json)?;
    println!("[INFO] Da tao file cau hinh mac dinh '{RULES_FILE}'.");
    Ok(rules)
}

// [M] Phân loại file dựa trên bảng `Rules` đọc từ rules.json thay vì hard-code
fn classify_file(path: &Path, rules: &Rules) -> String {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_lowercase())
        .unwrap_or_default();

    for (category, exts) in &rules.categories {
        if exts.iter().any(|e| e.eq_ignore_ascii_case(&ext)) {
            return category.clone();
        }
    }
    rules.default_category.clone()
}

// [M] Bỏ qua file đang tải dở và các file nội bộ của chính chương trình
fn is_ignored_file(path: &Path) -> bool {
    if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
        if name == HISTORY_FILE || name == RULES_FILE {
            return true;
        }
    }

    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_lowercase())
        .unwrap_or_default();

    matches!(ext.as_str(), "crdownload" | "part" | "tmp" | "download")
}

// [M] Ghi nối thêm 1 bản ghi di chuyển vào .organizer_history.json
fn append_history(target_dir: &Path, from: &Path, to: &Path) -> io::Result<()> {
    let history_path = target_dir.join(HISTORY_FILE);
    let mut records: Vec<MoveRecord> = if history_path.exists() {
        let content = fs::read_to_string(&history_path)?;
        serde_json::from_str(&content).unwrap_or_default()
    } else {
        Vec::new()
    };

    records.push(MoveRecord {
        from: from.to_path_buf(),
        to: to.to_path_buf(),
    });

    let json = serde_json::to_string_pretty(&records)
        .map_err(|e| io::Error::new(io::ErrorKind::Other, e))?;
    fs::write(history_path, json)
}

// [M] Hoàn tác toàn bộ các file đã di chuyển theo chiều ngược lại
fn undo_moves(target_dir: &Path) -> io::Result<()> {
    let history_path = target_dir.join(HISTORY_FILE);
    if !history_path.exists() {
        println!(
            "[UNDO] Khong co lich su di chuyen nao trong '{}'.",
            target_dir.display()
        );
        return Ok(());
    }

    let content = fs::read_to_string(&history_path)?;
    let records: Vec<MoveRecord> = serde_json::from_str(&content).unwrap_or_default();
    if records.is_empty() {
        println!("[UNDO] Lich su rong.");
        return Ok(());
    }

    let mut restored = 0_usize;
    let mut remaining = Vec::new();

    for rec in records.into_iter().rev() {
        if !rec.to.exists() {
            println!("[SKIP] Khong tim thay file '{}'.", rec.to.display());
            continue;
        }
        match fs::rename(&rec.to, &rec.from) {
            Ok(()) => {
                println!("[UNDO] {}  --->  {}", rec.to.display(), rec.from.display());
                restored += 1;
            }
            Err(e) => {
                eprintln!("[LOI] Khong the hoan tac '{}': {e}", rec.to.display());
                remaining.push(rec);
            }
        }
    }

    if remaining.is_empty() {
        let _ = fs::remove_file(history_path);
    } else {
        remaining.reverse();
        let json = serde_json::to_string_pretty(&remaining)
            .map_err(|e| io::Error::new(io::ErrorKind::Other, e))?;
        fs::write(history_path, json)?;
    }

    println!("\nHoan tat UNDO: da tra ve {restored} file.");
    Ok(())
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

fn organize_single_file(
    target_dir: &Path,
    src_path: &Path,
    rules: &Rules, // [M] Nhận quy tắc từ rules.json
    dry_run: bool,
) -> io::Result<bool> {
    if !src_path.is_file() || is_ignored_file(src_path) {
        return Ok(false);
    }

    let Some(file_name) = src_path.file_name() else {
        return Ok(false);
    };

    let category = classify_file(src_path, rules);
    let dest_dir = target_dir.join(&category);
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

    let mut last_err = None;
    for attempt in 0..3 {
        match fs::rename(src_path, &dest_path) {
            Ok(()) => {
                // [M] Ghi lịch sử ngay sau khi di chuyển thành công
                let _ = append_history(target_dir, src_path, &dest_path);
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

fn organize_dir(target_dir: &Path, rules: &Rules, dry_run: bool) -> io::Result<()> {
    let mut moved_count = 0_usize;

    for entry in WalkDir::new(target_dir)
        .min_depth(1)
        .max_depth(1)
        .into_iter()
        .filter_map(Result::ok)
    {
        if organize_single_file(target_dir, entry.path(), rules, dry_run)? {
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

fn watch_dir(
    target_dir: &Path,
    rules: &Rules,
    dry_run: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let (tx, rx) = mpsc::channel();
    let mut watcher = notify::recommended_watcher(move |res| {
        let _ = tx.send(res);
    })?;

    watcher.watch(target_dir, RecursiveMode::NonRecursive)?;

    println!(
        "[WATCH] Dang theo doi '{}' (Bam Ctrl+C de dung)...",
        target_dir.display()
    );

    for res in rx {
        let Ok(event) = res else { continue };

        let should_handle = matches!(
            event.kind,
            EventKind::Create(_) | EventKind::Modify(ModifyKind::Name(_))
        );
        if !should_handle {
            continue;
        }

        for path in event.paths {
            thread::sleep(Duration::from_millis(200));
            if path.exists() {
                if let Err(e) = organize_single_file(target_dir, &path, rules, dry_run) {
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
    let watch_mode = args.iter().any(|a| a == "--watch");
    let undo_mode = args.iter().any(|a| a == "--undo"); // [M] Cờ hoàn tác

    let target = args
        .iter()
        .skip(1)
        .find(|a| !a.starts_with("--"))
        .map(PathBuf::from);

    let Some(target_dir) = target else {
        eprintln!("Cach dung: cargo run -- <duong_dan_thu_muc> [--dry-run] [--watch] [--undo]");
        eprintln!("Vi du:     cargo run -- ./test_downloads --undo");
        return Ok(());
    };

    if !target_dir.is_dir() {
        eprintln!(
            "Loi: '{}' khong phai la thu muc hop le.",
            target_dir.display()
        );
        return Ok(());
    }

    // [M] Nếu truyền --undo thì hoàn tác ngay và thoát
    if undo_mode {
        undo_moves(&target_dir)?;
        return Ok(());
    }

    // [M] Nạp quy tắc từ rules.json
    let rules = load_or_init_rules()?;

    if watch_mode {
        watch_dir(&target_dir, &rules, dry_run)?;
    } else {
        organize_dir(&target_dir, &rules, dry_run)?;
    }

    Ok(())
}

// 3. Chạy và kiểm tra
// PowerShell

// # 1. Tạo vài file mới trong test_downloads
// New-Item test_downloads\demo.pdf, test_downloads\banner.png, test_downloads\notes.txt | Out-Null

// # 2. Chạy dọn dẹp (lần đầu sẽ tự tạo file rules.json ngay trong thư mục project)
// cargo run -- ./test_downloads

// # 3. Hoàn tác toàn bộ file vừa di chuyển về lại thư mục gốc test_downloads
// cargo run -- ./test_downloads --undo
// Get-ChildItem ./test_downloads
// Bạn cũng có thể mở rules.json thêm một nhóm mới (vd: "Design": ["psd", "fig", "ai"]) rồi thả file .psd vào test_downloads để thấy nó tự phân loại mà không cần sửa code Rust.

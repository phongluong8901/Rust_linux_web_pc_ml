use chrono::Local;
use std::env;
use std::error::Error;
use std::fs::{self, File};
use std::path::Path;
use std::time::Instant;
use walkdir::{DirEntry, WalkDir};

// Danh sách tên thư mục rác không cần đưa vào bản sao lưu mã nguồn
const IGNORED_DIRS: &[&str] = &[
    "target",
    "node_modules",
    ".git",
    "dist",
    "build",
    "__pycache__",
    ".venv",
];

// Kiểm tra xem một mục duyệt có phải thư mục nằm trong danh sách loại trừ hay không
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

fn main() -> Result<(), Box<dyn Error>> {
    // Cú pháp: cargo run --release -- [thu_muc_du_an] [thu_muc_luu_backup]
    let src_arg = env::args().nth(1).unwrap_or_else(|| "..".to_string());
    let out_dir_arg = env::args().nth(2).unwrap_or_else(|| "backups".to_string());

    let src_dir = Path::new(&src_arg);
    if !src_dir.exists() {
        return Err(format!("Thu muc nguon khong ton tai: {src_arg}").into());
    }

    let out_dir = Path::new(&out_dir_arg);
    fs::create_dir_all(out_dir)?;

    // Đặt tên file backup tự động theo thời gian hiện tại
    let timestamp = Local::now().format("%Y%m%d_%H%M%S");
    let archive_name = format!("backup_{timestamp}.tar.zst");
    let archive_path = out_dir.join(&archive_name);

    let started = Instant::now();

    // 1. Khởi tạo bộ nén zstd mức 3 (cân bằng tốc độ và tỉ lệ nén) ở chế độ đa luồng
    let out_file = File::create(&archive_path)?;
    let mut zstd_encoder = zstd::stream::write::Encoder::new(out_file, 3)?;
    let threads = std::thread::available_parallelism()
        .map(|n| n.get() as u32)
        .unwrap_or(4);
    zstd_encoder.multithread(threads)?;

    // 2. Nối luồng tar trực tiếp vào zstd_encoder (nén streaming, không tạo file .tar tạm trên đĩa)
    let mut tar_builder = tar::Builder::new(zstd_encoder);

    let mut file_count = 0_usize;
    let mut raw_bytes = 0_u64;
    let out_dir_canon = fs::canonicalize(out_dir).ok();

    let walker = WalkDir::new(src_dir)
        .into_iter()
        .filter_entry(|e| !is_ignored(e)); // Bỏ qua ngay lập tức không đi sâu vào target/, node_modules/...

    for entry in walker.filter_map(Result::ok) {
        if !entry.file_type().is_file() {
            continue;
        }
        let path = entry.path();

        // Tránh tự nén chính thư mục backups nếu backups nằm bên trong thư mục nguồn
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

    // 3. Kết thúc luồng tar và xả toàn bộ bộ đệm zstd xuống đĩa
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

    println!("[BACKUP] Nguon       : {src_arg}");
    println!("[BACKUP] File nen    : {}", archive_path.display());
    println!("[BACKUP] So file     : {file_count} (da bo qua target/, node_modules/, .git/...)");
    println!(
        "[BACKUP] Dung luong  : {} -> {} ({:.1}% so voi ban goc)",
        format_bytes(raw_bytes),
        format_bytes(compressed_bytes),
        ratio
    );
    println!(
        "[DONE]   Hoan tat trong {:.2} ms ({:.1} MB/s, {threads} luong CPU)",
        elapsed_s * 1000.0,
        speed_mb_s
    );

    Ok(())
}

// 4. Chạy và kiểm tra
// # Nén toàn bộ thư mục nhóm 12 (tự động bỏ qua toàn bộ thư mục target/ nặng hàng trăm MB)
// cargo run --release -- .. backups

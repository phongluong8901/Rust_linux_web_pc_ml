// Sang Bước 3 (bước cuối của dedup-scanner): bổ sung chế độ dọn dẹp an toàn (mặc định là --dry-run chỉ xem trước file nào sẽ giữ/xóa, truyền --delete mới thực sự xóa các bản sao trùng lặp và giữ lại đúng 1 bản gốc đầu tiên trong mỗi nhóm) kèm xuất báo cáo JSON (--out dedup_report.json).

use rayon::prelude::*;
use std::collections::HashMap;
use std::env;
use std::error::Error;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::Instant;
use walkdir::WalkDir;

const PARTIAL_HASH_BYTES: usize = 4 * 1024;
const READ_BUF_SIZE: usize = 64 * 1024;

// [M] Cấu hình chạy từ dòng lệnh
struct Config {
    target_dir: String,
    delete: bool, // false = chỉ xem trước (dry-run), true = xóa thật các bản sao
    out_json: Option<String>, // Đường dẫn xuất báo cáo JSON (tùy chọn)
}

fn parse_args() -> Result<Config, Box<dyn Error>> {
    let raw: Vec<String> = env::args().skip(1).collect();
    let mut target_dir = None;
    let mut delete = false;
    let mut out_json = None;

    let mut i = 0;
    while i < raw.len() {
        match raw[i].as_str() {
            "--delete" => {
                delete = true;
                i += 1;
            }
            "--dry-run" => {
                delete = false;
                i += 1;
            }
            "--out" | "-o" => {
                let val = raw.get(i + 1).ok_or("Thieu ten file sau co --out")?;
                out_json = Some(val.clone());
                i += 2;
            }
            arg if arg.starts_with('-') => {
                return Err(format!("Co khong hop le: {arg}").into());
            }
            arg => {
                if target_dir.is_none() {
                    target_dir = Some(arg.to_string());
                }
                i += 1;
            }
        }
    }

    Ok(Config {
        target_dir: target_dir.unwrap_or_else(|| "test_data".to_string()),
        delete,
        out_json,
    })
}

fn hash_file_partial(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut buf = [0_u8; PARTIAL_HASH_BYTES];
    let n = file.read(&mut buf)?;
    Ok(blake3::hash(&buf[..n]).to_hex().to_string())
}

fn hash_file_full(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = blake3::Hasher::new();
    let mut buf = [0_u8; READ_BUF_SIZE];

    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }

    Ok(hasher.finalize().to_hex().to_string())
}

fn ensure_sample_workspace(dir: &Path) -> Result<(), Box<dyn Error>> {
    if dir.exists() {
        return Ok(());
    }
    fs::create_dir_all(dir.join("sub_a"))?;
    fs::create_dir_all(dir.join("sub_b"))?;

    let payload_1 = "Noi dung tai lieu quan trong so 1 - Rust & Blake3!\n".repeat(200);
    let payload_2 = "Du lieu log he thong ngay 16/12/2026.\n".repeat(150);

    fs::write(dir.join("doc_goc.txt"), &payload_1)?;
    fs::write(dir.join("sub_a/doc_ban_sao.txt"), &payload_1)?;
    fs::write(dir.join("sub_b/doc_backup.txt"), &payload_1)?;
    fs::write(dir.join("log_1.txt"), &payload_2)?;
    fs::write(dir.join("sub_a/log_copy.txt"), &payload_2)?;
    fs::write(
        dir.join("unique_file.txt"),
        "File duy nhat khong trung voi ai.",
    )?;

    Ok(())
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

// [M] Escape chuỗi an toàn khi xuất JSON (đặc biệt dấu `\` trong đường dẫn Windows)
fn escape_json(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

// [M] Xuất danh sách nhóm file trùng lặp ra file JSON
fn write_json_report(
    path: &str,
    target_dir: &str,
    mode: &str,
    total_wasted: u64,
    groups: &[(String, u64, Vec<PathBuf>)],
) -> Result<(), Box<dyn Error>> {
    let mut json = String::new();
    json.push_str("{\n");
    json.push_str(&format!("  \"target\": \"{}\",\n", escape_json(target_dir)));
    json.push_str(&format!("  \"mode\": \"{mode}\",\n"));
    json.push_str(&format!("  \"duplicate_groups\": {},\n", groups.len()));
    json.push_str(&format!("  \"reclaimable_bytes\": {total_wasted},\n"));
    json.push_str("  \"groups\": [\n");

    for (g_idx, (hash, size, paths)) in groups.iter().enumerate() {
        let keep = paths[0].to_string_lossy();
        json.push_str("    {\n");
        json.push_str(&format!("      \"blake3\": \"{hash}\",\n"));
        json.push_str(&format!("      \"size_bytes\": {size},\n"));
        json.push_str(&format!("      \"keep\": \"{}\",\n", escape_json(&keep)));
        json.push_str("      \"duplicates\": [\n");

        for (p_idx, dup) in paths[1..].iter().enumerate() {
            let comma = if p_idx + 1 < paths.len() - 1 { "," } else { "" };
            json.push_str(&format!(
                "        \"{}\"{comma}\n",
                escape_json(&dup.to_string_lossy())
            ));
        }

        let g_comma = if g_idx + 1 < groups.len() { "," } else { "" };
        json.push_str("      ]\n");
        json.push_str(&format!("    }}{g_comma}\n"));
    }

    json.push_str("  ]\n}\n");
    fs::write(path, json)?;
    Ok(())
}

fn main() -> Result<(), Box<dyn Error>> {
    // Cú pháp: cargo run --release -- [thu_muc] [--dry-run | --delete] [--out report.json]
    let cfg = parse_args()?;
    let target_dir = Path::new(&cfg.target_dir);

    if cfg.target_dir == "test_data" {
        ensure_sample_workspace(target_dir)?;
    }
    if !target_dir.exists() {
        return Err(format!("Thu muc khong ton tai: {}", cfg.target_dir).into());
    }

    let started = Instant::now();

    // 1. Gom nhóm theo kích thước
    let mut by_size: HashMap<u64, Vec<PathBuf>> = HashMap::new();
    let mut total_files = 0_usize;

    for entry in WalkDir::new(target_dir).into_iter().filter_map(Result::ok) {
        if !entry.file_type().is_file() {
            continue;
        }
        if let Ok(meta) = entry.metadata() {
            let size = meta.len();
            if size == 0 {
                continue;
            }
            total_files += 1;
            by_size.entry(size).or_default().push(entry.into_path());
        }
    }

    let size_candidates: Vec<(u64, PathBuf)> = by_size
        .into_iter()
        .filter(|(_, paths)| paths.len() > 1)
        .flat_map(|(size, paths)| paths.into_iter().map(move |p| (size, p)))
        .collect();

    // 2. Tầng 1: Băm 4KB đầu tiên song song
    let partial_hashed: Vec<((u64, String), PathBuf)> = size_candidates
        .par_iter()
        .filter_map(|(size, path)| match hash_file_partial(path) {
            Ok(p_hash) => Some(((*size, p_hash), path.clone())),
            Err(err) => {
                eprintln!(
                    "[WARN] Bo qua '{}' (loi doc 4KB dau: {err})",
                    path.display()
                );
                None
            }
        })
        .collect();

    let mut by_partial: HashMap<(u64, String), Vec<PathBuf>> = HashMap::new();
    for (key, path) in partial_hashed {
        by_partial.entry(key).or_default().push(path);
    }

    let full_candidates: Vec<(u64, PathBuf)> = by_partial
        .into_iter()
        .filter(|(_, paths)| paths.len() > 1)
        .flat_map(|((size, _), paths)| paths.into_iter().map(move |p| (size, p)))
        .collect();

    // 3. Tầng 2: Băm toàn bộ file song song
    let full_hashed: Vec<(String, u64, PathBuf)> = full_candidates
        .par_iter()
        .filter_map(|(size, path)| match hash_file_full(path) {
            Ok(hash) => Some((hash, *size, path.clone())),
            Err(err) => {
                eprintln!("[WARN] Bo qua '{}' (loi doc full: {err})", path.display());
                None
            }
        })
        .collect();

    let mut by_hash: HashMap<String, (u64, Vec<PathBuf>)> = HashMap::new();
    for (hash, size, path) in full_hashed {
        let entry = by_hash.entry(hash).or_insert_with(|| (size, Vec::new()));
        entry.1.push(path);
    }

    // 4. Sắp xếp: trong mỗi nhóm ưu tiên giữ lại file có đường dẫn ngắn nhất (thường là bản gốc ngoài cùng)
    let mut dup_groups: Vec<(String, u64, Vec<PathBuf>)> = by_hash
        .into_iter()
        .filter(|(_, (_, paths))| paths.len() > 1)
        .map(|(hash, (size, mut paths))| {
            paths.sort_by(|a, b| {
                a.as_os_str()
                    .len()
                    .cmp(&b.as_os_str().len())
                    .then_with(|| a.cmp(b))
            });
            (hash, size, paths)
        })
        .collect();

    dup_groups.sort_by_key(|(_, size, paths)| std::cmp::Reverse(*size * (paths.len() as u64 - 1)));

    let mode_label = if cfg.delete { "DELETE" } else { "DRY-RUN" };
    println!(
        "[SCAN] Che do: {mode_label} | Tong file: {total_files} | Nhom trung lap: {}\n",
        dup_groups.len()
    );

    let mut total_wasted = 0_u64;
    let mut deleted_files = 0_usize;
    let mut freed_bytes = 0_u64;

    // 5. [M] Hiển thị kế hoạch giữ/xóa và thực thi xóa nếu có cờ --delete
    for (idx, (hash, size, paths)) in dup_groups.iter().enumerate() {
        let wasted = *size * (paths.len() as u64 - 1);
        total_wasted += wasted;
        println!(
            "  Nhom #{:<2} | Hash: {}.. | Size: {} x {} file (Lang phi: {})",
            idx + 1,
            &hash[..12],
            format_bytes(*size),
            paths.len(),
            format_bytes(wasted)
        );
        println!("    [KEEP]   {}", paths[0].display());

        for dup in &paths[1..] {
            if cfg.delete {
                match fs::remove_file(dup) {
                    Ok(()) => {
                        deleted_files += 1;
                        freed_bytes += *size;
                        println!("    [DEL OK] {}", dup.display());
                    }
                    Err(err) => {
                        eprintln!("    [DEL ERR] {} ({err})", dup.display());
                    }
                }
            } else {
                println!("    [WOULD DEL] {}", dup.display());
            }
        }
        println!();
    }

    if let Some(report_path) = &cfg.out_json {
        write_json_report(
            report_path,
            &cfg.target_dir,
            mode_label,
            total_wasted,
            &dup_groups,
        )?;
        println!("[EXPORT] Da luu bao cao JSON -> {report_path}");
    }

    if cfg.delete {
        println!(
            "[DONE] Hoan tat trong {:.1} ms | Da xoa {} file, giai phong {}.",
            started.elapsed().as_secs_f64() * 1000.0,
            deleted_files,
            format_bytes(freed_bytes)
        );
    } else {
        println!(
            "[DONE] Hoan tat trong {:.1} ms | Co the giai phong {} (them co `--delete` de xoa that).",
            started.elapsed().as_secs_f64() * 1000.0,
            format_bytes(total_wasted)
        );
    }

    Ok(())
}

// 2. Chạy và kiểm tra
// # 1. Xem trước kế hoạch dọn dẹp (mặc định --dry-run) và xuất báo cáo JSON trên test_data
// cargo run --release -- test_data --out dedup_report.json
// Get-Content dedup_report.json

// # 2. Thực hiện xóa thật các bản sao trùng lặp trong test_data (giữ lại doc_goc.txt và log_1.txt)
// cargo run --release -- test_data --delete

// Bước 2: Tối ưu băm 2 tầng (Partial Hash 4KB → Full Hash blake3)
// Khi quét ổ đĩa có nhiều file lớn (video, ISO, model AI) vô tình cùng kích thước nhưng khác nội dung, băm toàn bộ file ngay từ đầu sẽ tốn I/O. Ta thêm tầng lọc Partial Hash (chỉ đọc và băm 4KB đầu tiên), chỉ khi cả kích thước lẫn 4KB đầu giống hệt nhau mới băm toàn bộ file.

use rayon::prelude::*;
use std::collections::HashMap;
use std::env;
use std::error::Error;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::Instant;
use walkdir::WalkDir;

const PARTIAL_HASH_BYTES: usize = 4 * 1024; // [M] Chỉ đọc 4KB đầu tiên cho vòng lọc nhanh
const READ_BUF_SIZE: usize = 64 * 1024;

// [M] Tầng 1: Băm nhanh tối đa 4KB đầu tiên của file bằng blake3
fn hash_file_partial(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut buf = [0_u8; PARTIAL_HASH_BYTES];
    let n = file.read(&mut buf)?;
    Ok(blake3::hash(&buf[..n]).to_hex().to_string())
}

// Tầng 2: Băm toàn bộ nội dung file theo kiểu streaming 64KB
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

fn main() -> Result<(), Box<dyn Error>> {
    let target_arg = env::args()
        .nth(1)
        .unwrap_or_else(|| "test_data".to_string());
    let target_dir = Path::new(&target_arg);

    if target_arg == "test_data" {
        ensure_sample_workspace(target_dir)?;
    }
    if !target_dir.exists() {
        return Err(format!("Thu muc khong ton tai: {target_arg}").into());
    }

    let started = Instant::now();

    // 1. Gom nhóm theo kích thước file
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

    // 2. [M] Tầng 1: Băm song song 4KB đầu tiên để loại sớm các file khác nội dung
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

    // Chỉ giữ các ứng viên trùng cả kích thước lẫn 4KB đầu tiên
    let full_candidates: Vec<(u64, PathBuf)> = by_partial
        .into_iter()
        .filter(|(_, paths)| paths.len() > 1)
        .flat_map(|((size, _), paths)| paths.into_iter().map(move |p| (size, p)))
        .collect();

    println!(
        "[SCAN] Tong file: {} | Cung size: {} | Trung 4KB dau (can bam full): {}",
        total_files,
        size_candidates.len(),
        full_candidates.len()
    );

    // 3. [M] Tầng 2: Băm toàn bộ file song song trên đa nhân CPU
    let full_hashed: Vec<(String, u64, PathBuf)> = full_candidates
        .par_iter()
        .filter_map(|(size, path)| {
            // File <= 4KB thực tế đã được băm đủ ở tầng 1, nhưng băm lại rất nhanh và đảm bảo đồng nhất mã hash
            match hash_file_full(path) {
                Ok(hash) => Some((hash, *size, path.clone())),
                Err(err) => {
                    eprintln!("[WARN] Bo qua '{}' (loi doc full: {err})", path.display());
                    None
                }
            }
        })
        .collect();

    // 4. Gom nhóm kết quả trùng lặp hoàn toàn
    let mut by_hash: HashMap<String, (u64, Vec<PathBuf>)> = HashMap::new();
    for (hash, size, path) in full_hashed {
        let entry = by_hash.entry(hash).or_insert_with(|| (size, Vec::new()));
        entry.1.push(path);
    }

    let mut dup_groups: Vec<(String, u64, Vec<PathBuf>)> = by_hash
        .into_iter()
        .filter(|(_, (_, paths))| paths.len() > 1)
        .map(|(hash, (size, mut paths))| {
            paths.sort();
            (hash, size, paths)
        })
        .collect();

    dup_groups.sort_by_key(|(_, size, paths)| std::cmp::Reverse(*size * (paths.len() as u64 - 1)));

    let mut total_wasted = 0_u64;
    println!(
        "\n[RESULT] Phat hien {} nhom file trung lap:\n",
        dup_groups.len()
    );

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
        for p in paths {
            println!("    - {}", p.display());
        }
        println!();
    }

    println!(
        "[DONE] Hoan tat trong {:.1} ms | Tong dung luong co the giai phong: {}",
        started.elapsed().as_secs_f64() * 1000.0,
        format_bytes(total_wasted)
    );

    Ok(())
}

// 2. Chạy và kiểm tra
// # Quét toàn bộ thư mục proj11_localAI_inference (2 cấp lên)
// cargo run --release -- ..\..\proj11_localAI_inference

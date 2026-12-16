use rayon::prelude::*; // Cung cấp .par_iter() để băm song song trên toàn bộ nhân CPU
use std::collections::HashMap; // Gom nhóm file theo kích thước (u64) và theo mã băm blake3
use std::env; // Đọc đường dẫn thư mục cần quét từ dòng lệnh
use std::error::Error; // Kiểu lỗi tổng quát cho hàm main
use std::fs::{self, File}; // Mở file đọc nhị phân và tạo dữ liệu mẫu để test
use std::io::{self, Read}; // Đọc file theo từng khối buffer 64KB (không nạp cả file vào RAM)
use std::path::{Path, PathBuf}; // Quản lý đường dẫn file
use std::time::Instant; // Đo tốc độ quét và băm
use walkdir::WalkDir; // Duyệt đệ quy toàn bộ thư mục con

const READ_BUF_SIZE: usize = 64 * 1024; // Bộ đệm đọc 64KB cho mỗi luồng worker

// Băm toàn bộ nội dung 1 file bằng blake3 theo kiểu streaming (tốn rất ít RAM)
fn hash_file_blake3(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = blake3::Hasher::new();
    let mut buf = [0_u8; READ_BUF_SIZE];

    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]); // Cập nhật từng khối 64KB vào bộ băm SIMD
    }

    Ok(hasher.finalize().to_hex().to_string())
}

// Tạo thư mục test_data có sẵn vài file trùng lặp nội dung (nhưng khác tên) để kiểm tra ngay
fn ensure_sample_workspace(dir: &Path) -> Result<(), Box<dyn Error>> {
    if dir.exists() {
        return Ok(());
    }
    fs::create_dir_all(dir.join("sub_a"))?;
    fs::create_dir_all(dir.join("sub_b"))?;

    let payload_1 = "Noi dung tai lieu quan trong so 1 - Rust & Blake3!\n".repeat(200);
    let payload_2 = "Du lieu log he thong ngay 16/12/2026.\n".repeat(150);

    fs::write(dir.join("doc_goc.txt"), &payload_1)?;
    fs::write(dir.join("sub_a/doc_ban_sao.txt"), &payload_1)?; // Trùng với doc_goc.txt
    fs::write(dir.join("sub_b/doc_backup.txt"), &payload_1)?; // Trùng với doc_goc.txt
    fs::write(dir.join("log_1.txt"), &payload_2)?;
    fs::write(dir.join("sub_a/log_copy.txt"), &payload_2)?; // Trùng với log_1.txt
    fs::write(
        dir.join("unique_file.txt"),
        "File duy nhat khong trung voi ai.",
    )?;

    Ok(())
}

// Định dạng dung lượng byte sang chuỗi dễ đọc (B, KB, MB, GB)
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
    // Cú pháp: cargo run --release -- [thu_muc_can_quet]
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

    // 1. Duyệt toàn bộ file bằng WalkDir và gom nhóm theo kích thước (size)
    let mut by_size: HashMap<u64, Vec<PathBuf>> = HashMap::new();
    let mut total_files = 0_usize;

    for entry in WalkDir::new(target_dir).into_iter().filter_map(Result::ok) {
        if !entry.file_type().is_file() {
            continue;
        }
        if let Ok(meta) = entry.metadata() {
            let size = meta.len();
            if size == 0 {
                continue; // Bỏ qua file rỗng 0 byte
            }
            total_files += 1;
            by_size.entry(size).or_default().push(entry.into_path());
        }
    }

    // 2. Chỉ giữ lại các file có ít nhất 1 file khác cùng kích thước để đưa vào băm blake3
    let candidates: Vec<(u64, PathBuf)> = by_size
        .into_iter()
        .filter(|(_, paths)| paths.len() > 1)
        .flat_map(|(size, paths)| paths.into_iter().map(move |p| (size, p)))
        .collect();

    println!(
        "[SCAN] Thu muc: '{target_arg}' | Tong file: {total_files} | Ung vien cung kich thuoc: {}",
        candidates.len()
    );

    // 3. Băm song song toàn bộ ứng viên trên đa nhân CPU bằng rayon + blake3
    let hashed: Vec<(String, u64, PathBuf)> = candidates
        .par_iter()
        .filter_map(|(size, path)| match hash_file_blake3(path) {
            Ok(hash) => Some((hash, *size, path.clone())),
            Err(err) => {
                eprintln!("[WARN] Bo qua '{}' (loi doc: {err})", path.display());
                None
            }
        })
        .collect();

    // 4. Gom nhóm theo mã băm blake3 và lọc ra các nhóm có >= 2 file giống hệt nhau
    let mut by_hash: HashMap<String, (u64, Vec<PathBuf>)> = HashMap::new();
    for (hash, size, path) in hashed {
        let entry = by_hash.entry(hash).or_insert_with(|| (size, Vec::new()));
        entry.1.push(path);
    }

    let mut dup_groups: Vec<(String, u64, Vec<PathBuf>)> = by_hash
        .into_iter()
        .filter(|(_, (_, paths))| paths.len() > 1)
        .map(|(hash, (size, mut paths))| {
            paths.sort(); // Sắp xếp đường dẫn cố định để dễ quan sát
            (hash, size, paths)
        })
        .collect();

    // Sắp xếp nhóm có dung lượng lãng phí lớn nhất lên đầu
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

// 4. Chạy và kiểm tra
// # 1. Chạy thử trên thư mục test_data tự sinh (có sẵn 2 nhóm file trùng lặp)
// cargo run --release -- test_data

// # 2. Thử quét thật trên thư mục proj11_localAI_inference (sẽ thấy ngay các file onnxruntime.dll bị copy trùng!)
// cargo run --release -- ..\proj11_localAI_inference

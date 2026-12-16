use std::env;
use std::error::Error;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::time::Instant;
use walkdir::WalkDir;

const BLOCK_SIZE: usize = 4 * 1024; // Kích thước mỗi khối so sánh delta (4KB)

// Thống kê kết quả đồng bộ cho 1 file
#[derive(Default)]
struct FileSyncStats {
    blocks_reused: usize,  // Số khối 4KB giống hệt nhau -> bỏ qua không ghi lại
    blocks_written: usize, // Số khối 4KB khác biệt -> phải ghi đè
    bytes_written: u64,    // Tổng dung lượng thực sự ghi xuống đĩa
    total_bytes: u64,      // Tổng dung lượng file nguồn
}

// Đọc đủ `buf.len()` byte hoặc dừng khi chạm EOF
fn read_chunk(file: &mut File, buf: &mut [u8]) -> io::Result<usize> {
    let mut total = 0;
    while total < buf.len() {
        let n = file.read(&mut buf[total..])?;
        if n == 0 {
            break;
        }
        total += n;
    }
    Ok(total)
}

// Đồng bộ 1 file từ `src` sang `dst` theo cơ chế so sánh từng khối 4KB bằng blake3
fn sync_file_delta(src: &Path, dst: &Path) -> io::Result<FileSyncStats> {
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent)?;
    }

    let mut src_file = File::open(src)?;
    let src_len = src_file.metadata()?.len();
    let mut stats = FileSyncStats {
        total_bytes: src_len,
        ..Default::default()
    };

    // Nếu file đích chưa tồn tại, tạo mới và ghi toàn bộ
    if !dst.exists() {
        let mut dst_file = File::create(dst)?;
        let mut buf = vec![0_u8; BLOCK_SIZE];
        loop {
            let n = read_chunk(&mut src_file, &mut buf)?;
            if n == 0 {
                break;
            }
            dst_file.write_all(&buf[..n])?;
            stats.blocks_written += 1;
            stats.bytes_written += n as u64;
        }
        return Ok(stats);
    }

    // Nếu file đích đã tồn tại, mở ở chế độ đọc + ghi để so sánh từng khối 4KB
    let mut dst_file = OpenOptions::new().read(true).write(true).open(dst)?;
    let mut src_buf = vec![0_u8; BLOCK_SIZE];
    let mut dst_buf = vec![0_u8; BLOCK_SIZE];
    let mut offset = 0_u64;

    loop {
        let src_n = read_chunk(&mut src_file, &mut src_buf)?;
        if src_n == 0 {
            break;
        }

        let dst_n = read_chunk(&mut dst_file, &mut dst_buf)?;
        let same_block =
            src_n == dst_n && blake3::hash(&src_buf[..src_n]) == blake3::hash(&dst_buf[..dst_n]);

        if same_block {
            stats.blocks_reused += 1;
        } else {
            // Chỉ ghi đè đúng vị trí khối bị thay đổi
            dst_file.seek(SeekFrom::Start(offset))?;
            dst_file.write_all(&src_buf[..src_n])?;
            stats.blocks_written += 1;
            stats.bytes_written += src_n as u64;
        }

        offset += src_n as u64;
    }

    // Cắt bớt phần dư nếu file đích cũ dài hơn file nguồn mới
    if dst_file.metadata()?.len() > src_len {
        dst_file.set_len(src_len)?;
    }

    Ok(stats)
}

// Tạo cặp thư mục mẫu (test_src, test_dst) có file 100KB chỉ lệch đúng 2 khối để kiểm chứng Delta Sync
fn ensure_sample_dirs(src_dir: &Path, dst_dir: &Path) -> Result<(), Box<dyn Error>> {
    if src_dir.exists() {
        return Ok(());
    }
    fs::create_dir_all(src_dir.join("notes"))?;
    fs::create_dir_all(dst_dir.join("notes"))?;

    // 1. File lớn 100KB: bản nguồn và bản đích giống nhau 92%, chỉ sửa 2 khối (đầu và giữa)
    let mut big_dst = vec![b'A'; 100 * 1024];
    let mut big_src = big_dst.clone();
    big_src[0..100].fill(b'X'); // Sửa khối #0
    big_src[40 * 1024..40 * 1024 + 50].fill(b'Y'); // Sửa khối #10
    big_dst[0] = b'A';

    fs::write(src_dir.join("big_data.bin"), &big_src)?;
    fs::write(dst_dir.join("big_data.bin"), &big_dst)?;

    // 2. File giống hệt nhau hoàn toàn
    fs::write(src_dir.join("notes/same.txt"), "Khong co thay doi nao.")?;
    fs::write(dst_dir.join("notes/same.txt"), "Khong co thay doi nao.")?;

    // 3. File mới chỉ có ở nguồn
    fs::write(
        src_dir.join("notes/new_file.txt"),
        "File moi can dong bo sang dich.",
    )?;

    Ok(())
}

fn main() -> Result<(), Box<dyn Error>> {
    // Cú pháp: cargo run --release -- [src_dir] [dst_dir]
    let src_arg = env::args().nth(1).unwrap_or_else(|| "test_src".to_string());
    let dst_arg = env::args().nth(2).unwrap_or_else(|| "test_dst".to_string());

    let src_dir = Path::new(&src_arg);
    let dst_dir = Path::new(&dst_arg);

    if src_arg == "test_src" && dst_arg == "test_dst" {
        ensure_sample_dirs(src_dir, dst_dir)?;
    }
    if !src_dir.exists() {
        return Err(format!("Thu muc nguon khong ton tai: {src_arg}").into());
    }

    let started = Instant::now();
    let mut total_bytes = 0_u64;
    let mut total_written = 0_u64;
    let mut synced_files = 0_usize;

    println!(
        "[RSYNC] Dong bo delta: '{src_arg}' -> '{dst_arg}' (Block = {} KB)\n",
        BLOCK_SIZE / 1024
    );

    for entry in WalkDir::new(src_dir).into_iter().filter_map(Result::ok) {
        if !entry.file_type().is_file() {
            continue;
        }
        let src_path = entry.path();
        let rel_path = src_path.strip_prefix(src_dir)?;
        let dst_path = dst_dir.join(rel_path);

        let stats = sync_file_delta(src_path, &dst_path)?;
        synced_files += 1;
        total_bytes += stats.total_bytes;
        total_written += stats.bytes_written;

        let status = if stats.blocks_written == 0 {
            "SKIP (100% giong)"
        } else if stats.blocks_reused == 0 {
            "NEW  (ghi moi)"
        } else {
            "DELTA"
        };

        println!(
            "  [{:<17}] {:<24} | Reused: {:>3} blk | Written: {:>3} blk ({} B / {} B)",
            status,
            rel_path.display(),
            stats.blocks_reused,
            stats.blocks_written,
            stats.bytes_written,
            stats.total_bytes
        );
    }

    let saved_pct = if total_bytes > 0 {
        (1.0 - (total_written as f64 / total_bytes as f64)) * 100.0
    } else {
        0.0
    };

    println!(
        "\n[DONE] Da dong bo {} file trong {:.2} ms | Ghi thuc te: {} B / {} B (Tiet kiem {:.1}% I/O)",
        synced_files,
        started.elapsed().as_secs_f64() * 1000.0,
        total_written,
        total_bytes,
        saved_pct
    );

    Ok(())
}

// 4. Chạy và kiểm tra
// # Lần 1: big_data.bin (100KB) chỉ ghi đúng 2 block 4KB = 8192 B (tiết kiệm >90% I/O)
// cargo run --release -- test_src test_dst

// # Lần 2: Chạy lại ngay lập tức -> toàn bộ file là SKIP (0 B ghi xuống đĩa)
// cargo run --release -- test_src test_dst

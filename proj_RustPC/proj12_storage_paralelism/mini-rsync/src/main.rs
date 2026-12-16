// Sang Bước 3 (bước cuối của mini-rsync): nâng cấp lên mô hình Client–Server qua TCP (tokio::net) để đồng bộ delta thực sự giữa 2 máy (hoặc 2 thư mục qua 127.0.0.1), kèm cờ --delete xóa file thừa ở máy đích.
// Cơ chế giao thức Delta qua TCP:
// Server gửi danh sách file (đường dẫn tương đối + kích thước) trong thư mục nguồn.
// Với từng file, Client băm các khối 4KB hiện có ở máy đích bằng blake3 rồi gửi danh sách chữ ký (32 byte/khối) lên Server.
// Server đối chiếu từng khối 4KB của file nguồn với chữ ký Client gửi lên, chỉ truyền qua mạng những khối bị thay đổi, sau đó Client ghi đè đúng vị trí và cắt gọn kích thước file.

use std::collections::HashSet;
use std::env;
use std::error::Error;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use walkdir::WalkDir;

const BLOCK_SIZE: usize = 4 * 1024; // Kích thước mỗi khối so sánh delta (4KB)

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

// Tính danh sách mã băm blake3 (32 byte/khối) cho toàn bộ khối 4KB của 1 file hiện có
fn compute_file_block_hashes(path: &Path) -> io::Result<Vec<[u8; 32]>> {
    if !path.exists() {
        return Ok(Vec::new());
    }
    let mut file = File::open(path)?;
    let mut buf = vec![0_u8; BLOCK_SIZE];
    let mut hashes = Vec::new();

    loop {
        let n = read_chunk(&mut file, &mut buf)?;
        if n == 0 {
            break;
        }
        hashes.push(*blake3::hash(&buf[..n]).as_bytes());
    }
    Ok(hashes)
}

// Tạo thư mục mẫu nếu chưa có để test ngay trên localhost
fn ensure_sample_dirs(src_dir: &Path, dst_dir: &Path) -> Result<(), Box<dyn Error>> {
    if src_dir.exists() {
        return Ok(());
    }
    fs::create_dir_all(src_dir.join("notes"))?;
    fs::create_dir_all(dst_dir.join("notes"))?;

    let mut big_dst = vec![b'A'; 100 * 1024];
    let mut big_src = big_dst.clone();
    big_src[0..100].fill(b'X');
    big_src[40 * 1024..40 * 1024 + 50].fill(b'Y');
    big_dst[0] = b'A';

    fs::write(src_dir.join("big_data.bin"), &big_src)?;
    fs::write(dst_dir.join("big_data.bin"), &big_dst)?;
    fs::write(src_dir.join("notes/same.txt"), "Khong co thay doi nao.")?;
    fs::write(dst_dir.join("notes/same.txt"), "Khong co thay doi nao.")?;
    fs::write(src_dir.join("notes/new_file.txt"), "File moi can dong bo qua mang.")?;
    fs::write(dst_dir.join("notes/old_extra.txt"), "File thua o may dich.")?;

    Ok(())
}

// ==================== SERVER ====================

async fn handle_client(mut stream: TcpStream, src_dir: PathBuf) -> Result<(), Box<dyn Error>> {
    let peer = stream.peer_addr()?;
    println!("[SERVER] Client ket noi: {peer}");

    // 1. Quét toàn bộ file trong thư mục nguồn
    let mut files: Vec<(String, PathBuf, u64)> = Vec::new();
    for entry in WalkDir::new(&src_dir).into_iter().filter_map(Result::ok) {
        if !entry.file_type().is_file() {
            continue;
        }
        let abs_path = entry.into_path();
        let rel = abs_path
            .strip_prefix(&src_dir)?
            .to_string_lossy()
            .replace('\\', "/"); // Chuẩn hóa dấu `/` để tương thích Windows <-> Linux
        let size = fs::metadata(&abs_path)?.len();
        files.push((rel, abs_path, size));
    }

    // 2. Gửi danh sách file (manifest) sang Client
    stream.write_u32(files.len() as u32).await?;
    for (rel, _, size) in &files {
        let rel_bytes = rel.as_bytes();
        stream.write_u32(rel_bytes.len() as u32).await?;
        stream.write_all(rel_bytes).await?;
        stream.write_u64(*size).await?;
    }

    // 3. Với từng file: nhận chữ ký block từ Client -> chỉ gửi các block bị thay đổi
    let mut total_sent_bytes = 0_u64;
    let mut buf = vec![0_u8; BLOCK_SIZE];

    for (rel, abs_path, _) in &files {
        let client_block_count = stream.read_u32().await? as usize;
        let mut client_hashes = Vec::with_capacity(client_block_count);
        for _ in 0..client_block_count {
            let mut h = [0_u8; 32];
            stream.read_exact(&mut h).await?;
            client_hashes.push(h);
        }

        let mut file = File::open(abs_path)?;
        let mut block_idx = 0_u32;
        let mut sent_blocks = 0_usize;

        loop {
            let n = read_chunk(&mut file, &mut buf)?;
            if n == 0 {
                break;
            }
            let src_hash = *blake3::hash(&buf[..n]).as_bytes();
            let same = client_hashes
                .get(block_idx as usize)
                .map(|ch| ch == &src_hash)
                .unwrap_or(false);

            if !same {
                // Tag = 1: gửi khối dữ liệu thay đổi (index + len + payload)
                stream.write_u8(1).await?;
                stream.write_u32(block_idx).await?;
                stream.write_u32(n as u32).await?;
                stream.write_all(&buf[..n]).await?;
                sent_blocks += 1;
                total_sent_bytes += n as u64;
            }
            block_idx += 1;
        }

        // Tag = 0: kết thúc file hiện tại
        stream.write_u8(0).await?;
        println!("  [SERVER] {rel} -> da gui {sent_blocks} block thay doi");
    }

    stream.flush().await?;
    println!("[SERVER] Hoan tat dong bo cho {peer} (Tong gui qua mang: {total_sent_bytes} B)\n");
    Ok(())
}

async fn run_server(src_arg: &str, bind_addr: &str) -> Result<(), Box<dyn Error>> {
    let src_dir = PathBuf::from(src_arg);
    if src_arg == "test_src" {
        ensure_sample_dirs(&src_dir, Path::new("test_dst"))?;
    }
    if !src_dir.exists() {
        return Err(format!("Thu muc nguon khong ton tai: {src_arg}").into());
    }

    let listener = TcpListener::bind(bind_addr).await?;
    println!("[SERVER] Dang lang nghe tai {bind_addr} | Thu muc nguon: '{src_arg}'");

    loop {
        let (stream, _) = listener.accept().await?;
        let dir_clone = src_dir.clone();
        // Xử lý mỗi Client trên 1 task tokio độc lập
        tokio::spawn(async move {
            if let Err(e) = handle_client(stream, dir_clone).await {
                eprintln!("[SERVER ERR] {e}");
            }
        });
    }
}

// ==================== CLIENT ====================

async fn run_client(server_addr: &str, dst_arg: &str, delete_extra: bool) -> Result<(), Box<dyn Error>> {
    let dst_dir = PathBuf::from(dst_arg);
    fs::create_dir_all(&dst_dir)?;

    let started = Instant::now();
    let mut stream = TcpStream::connect(server_addr).await?;
    println!("[CLIENT] Da ket noi toi {server_addr} -> dich: '{dst_arg}'\n");

    // 1. Nhận danh sách file từ Server
    let file_count = stream.read_u32().await? as usize;
    let mut manifest: Vec<(String, u64)> = Vec::with_capacity(file_count);
    let mut server_rel_set: HashSet<String> = HashSet::with_capacity(file_count);

    for _ in 0..file_count {
        let name_len = stream.read_u32().await? as usize;
        let mut name_buf = vec![0_u8; name_len];
        stream.read_exact(&mut name_buf).await?;
        let rel = String::from_utf8(name_buf)?;
        let size = stream.read_u64().await?;
        server_rel_set.insert(rel.clone());
        manifest.push((rel, size));
    }

    let mut total_bytes = 0_u64;
    let mut total_recv_bytes = 0_u64;

    // 2. Đồng bộ delta từng file
    for (rel, src_size) in &manifest {
        let dst_path = dst_dir.join(rel);
        if let Some(parent) = dst_path.parent() {
            fs::create_dir_all(parent)?;
        }

        // Gửi danh sách chữ ký block 4KB hiện có ở máy đích lên Server
        let local_hashes = compute_file_block_hashes(&dst_path)?;
        stream.write_u32(local_hashes.len() as u32).await?;
        for h in &local_hashes {
            stream.write_all(h).await?;
        }
        stream.flush().await?;

        // Mở file đích để ghi đè đúng các block nhận về
        let mut dst_file = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .open(&dst_path)?;

        let mut recv_blocks = 0_usize;
        let mut recv_bytes = 0_u64;

        loop {
            let tag = stream.read_u8().await?;
            if tag == 0 {
                break; // Hết file
            }
            let block_idx = stream.read_u32().await?;
            let data_len = stream.read_u32().await? as usize;
            let mut data = vec![0_u8; data_len];
            stream.read_exact(&mut data).await?;

            let offset = (block_idx as u64) * (BLOCK_SIZE as u64);
            dst_file.seek(SeekFrom::Start(offset))?;
            dst_file.write_all(&data)?;

            recv_blocks += 1;
            recv_bytes += data_len as u64;
        }

        // Cắt bớt phần dư nếu file đích cũ dài hơn file nguồn
        if dst_file.metadata()?.len() != *src_size {
            dst_file.set_len(*src_size)?;
        }

        total_bytes += *src_size;
        total_recv_bytes += recv_bytes;

        let status = if recv_blocks == 0 {
            "SKIP (100% giong)"
        } else if local_hashes.is_empty() {
            "NEW  (tai moi)"
        } else {
            "DELTA"
        };

        println!(
            "  [{:<17}] {:<24} | Recv: {:>3} blk ({} B / {} B)",
            status, rel, recv_blocks, recv_bytes, src_size
        );
    }

    // 3. Nếu bật --delete, xóa các file thừa ở thư mục đích không có trên Server
    let mut deleted_count = 0_usize;
    if delete_extra {
        let mut extras = Vec::new();
        for entry in WalkDir::new(&dst_dir).into_iter().filter_map(Result::ok) {
            if !entry.file_type().is_file() {
                continue;
            }
            let p = entry.into_path();
            let rel = p
                .strip_prefix(&dst_dir)?
                .to_string_lossy()
                .replace('\\', "/");
            if !server_rel_set.contains(&rel) {
                extras.push((rel, p));
            }
        }
        for (rel, p) in extras {
            fs::remove_file(&p)?;
            deleted_count += 1;
            println!("  [DELETED EXTRA    ] {rel}");
        }
    }

    let saved_pct = if total_bytes > 0 {
        (1.0 - (total_recv_bytes as f64 / total_bytes as f64)) * 100.0
    } else {
        0.0
    };

    println!(
        "\n[DONE] Dong bo {} file trong {:.2} ms | Nhan qua mang: {} B / {} B (Tiet kiem {:.1}% bang thong) | Xoa thua: {}",
        manifest.len(),
        started.elapsed().as_secs_f64() * 1000.0,
        total_recv_bytes,
        total_bytes,
        saved_pct,
        deleted_count
    );

    Ok(())
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    // Cú pháp:
    //   1) Server: cargo run --release -- server [src_dir] [bind_addr]
    //   2) Client: cargo run --release -- client [server_addr] [dst_dir] [--delete]
    let args: Vec<String> = env::args().skip(1).collect();
    let mode = args.first().map(String::as_str).unwrap_or("");

    match mode {
        "server" => {
            let src_dir = args.get(1).map(String::as_str).unwrap_or("test_src");
            let bind_addr = args.get(2).map(String::as_str).unwrap_or("127.0.0.1:7878");
            run_server(src_dir, bind_addr).await?;
        }
        "client" => {
            let server_addr = args.get(1).map(String::as_str).unwrap_or("127.0.0.1:7878");
            let dst_dir = args.get(2).map(String::as_str).unwrap_or("test_dst");
            let delete_extra = args.iter().any(|a| a == "--delete");
            run_client(server_addr, dst_dir, delete_extra).await?;
        }
        _ => {
            println!("Cach dung:");
            println!("  Server: cargo run --release -- server [src_dir] [127.0.0.1:7878]");
            println!("  Client: cargo run --release -- client [127.0.0.1:7878] [dst_dir] [--delete]");
        }
    }

    Ok(())
}

// 3. Chạy thử trên 2 cửa sổ PowerShell
// Terminal 1 (Chạy Server):
// cargo run --release -- server test_src 127.0.0.1:7878
// Terminal 2 (Chạy Client đồng bộ delta + xóa file thừa):
// # Lần 1: big_data.bin chỉ truyền đúng 2 block thay đổi (8192 B / 102400 B), xóa old_extra.txt
// cargo run --release -- client 127.0.0.1:7878 test_dst --delete

// # Lần 2: chạy lại -> toàn bộ SKIP, 0 B truyền qua mạng
// cargo run --release -- client 127.0.0.1:7878 test_dst --delete


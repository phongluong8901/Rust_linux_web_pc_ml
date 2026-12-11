// Sang Bước 4 (Bước cuối của mini-rsync & chốt Tầng 4): Đồng bộ Delta nén zstd qua mạng TCP (tokio::net) theo mô hình Server ↔ Client.

// Một file binary duy nhất hỗ trợ 2 chế độ chạy qua tham số dòng lệnh:

// server: Lắng nghe TCP (127.0.0.1:9001), lưu file vào sync_dst, trả danh sách chữ ký block (BlockSig) cho Client, nhận gói Delta zstd để ghép file và gửi lại mã blake3 xác nhận (ACK).

// client: Theo dõi sync_src bằng notify → gửi yêu cầu đồng bộ/xóa qua TCP tới Server → đối chiếu blake3 ACK. (Tự chuẩn hóa dấu / trong đường dẫn nên Client Windows có thể sync thẳng sang Server Linux).

use notify::{Config, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use std::collections::HashMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;

const SRC_DIR: &str = "sync_src";
const DST_DIR: &str = "sync_dst";
const DEFAULT_ADDR: &str = "127.0.0.1:9001";
const BLOCK_SIZE: usize = 1024;
const DEBOUNCE_MS: u64 = 150;
const ZSTD_LEVEL: i32 = 3;

const OP_SYNC: u8 = 1;
const OP_DELETE: u8 = 2;

// =========================================================================
// KHỐI 1: ROLLING HASH (ADLER-32), DELTA & NÉN ZSTD
// =========================================================================
struct RollingHash {
    a: u32,
    b: u32,
    window_len: u32,
}

impl RollingHash {
    const MOD: u32 = 65521;

    fn new(block: &[u8]) -> Self {
        let mut a: u32 = 1;
        let mut b: u32 = 0;
        for &byte in block {
            a = (a + byte as u32) % Self::MOD;
            b = (b + a) % Self::MOD;
        }
        Self {
            a,
            b,
            window_len: block.len() as u32,
        }
    }

    fn digest(&self) -> u32 {
        (self.b << 16) | self.a
    }

    fn roll(&mut self, out_byte: u8, in_byte: u8) {
        let out_u = out_byte as u32;
        let in_u = in_byte as u32;
        self.a = (self.a + Self::MOD - out_u + in_u) % Self::MOD;
        let sub = (self.window_len * out_u + 1) % Self::MOD;
        self.b = (self.b + Self::MOD - sub + self.a) % Self::MOD;
    }
}

struct BlockSig {
    index: usize,
    weak: u32,
    strong: [u8; 32],
}

enum DeltaOp {
    CopyBlock(usize),
    Literal(Vec<u8>),
}

fn build_signatures(old_data: &[u8], block_size: usize) -> Vec<BlockSig> {
    old_data
        .chunks(block_size)
        .enumerate()
        .map(|(index, chunk)| BlockSig {
            index,
            weak: RollingHash::new(chunk).digest(),
            strong: *blake3::hash(chunk).as_bytes(),
        })
        .collect()
}

fn compute_delta(old_sigs: &[BlockSig], new_data: &[u8], block_size: usize) -> Vec<DeltaOp> {
    let mut lookup: HashMap<u32, Vec<&BlockSig>> = HashMap::new();
    for sig in old_sigs {
        lookup.entry(sig.weak).or_default().push(sig);
    }

    let mut ops = Vec::new();
    let mut literal_buf = Vec::new();
    let mut pos = 0usize;
    let mut roller: Option<RollingHash> = None;

    let flush_literal = |ops: &mut Vec<DeltaOp>, buf: &mut Vec<u8>| {
        if !buf.is_empty() {
            ops.push(DeltaOp::Literal(std::mem::take(buf)));
        }
    };

    while pos + block_size <= new_data.len() {
        let window = &new_data[pos..pos + block_size];
        let weak = match roller.as_mut() {
            Some(r) => r.digest(),
            None => {
                let r = RollingHash::new(window);
                let d = r.digest();
                roller = Some(r);
                d
            }
        };

        let mut matched_idx = None;
        if let Some(candidates) = lookup.get(&weak) {
            let strong = *blake3::hash(window).as_bytes();
            for sig in candidates {
                if sig.strong == strong {
                    matched_idx = Some(sig.index);
                    break;
                }
            }
        }

        if let Some(block_idx) = matched_idx {
            flush_literal(&mut ops, &mut literal_buf);
            ops.push(DeltaOp::CopyBlock(block_idx));
            pos += block_size;
            roller = None;
        } else {
            literal_buf.push(new_data[pos]);
            if pos + block_size < new_data.len() {
                if let Some(r) = roller.as_mut() {
                    r.roll(new_data[pos], new_data[pos + block_size]);
                }
            }
            pos += 1;
        }
    }

    if pos < new_data.len() {
        literal_buf.extend_from_slice(&new_data[pos..]);
    }
    flush_literal(&mut ops, &mut literal_buf);
    ops
}

fn apply_delta(old_data: &[u8], delta: &[DeltaOp], block_size: usize) -> Vec<u8> {
    let mut output = Vec::new();
    for op in delta {
        match op {
            DeltaOp::CopyBlock(idx) => {
                let start = idx * block_size;
                let end = (start + block_size).min(old_data.len());
                output.extend_from_slice(&old_data[start..end]);
            }
            DeltaOp::Literal(bytes) => output.extend_from_slice(bytes),
        }
    }
    output
}

fn encode_delta_zstd(delta: &[DeltaOp]) -> Result<Vec<u8>, std::io::Error> {
    let mut raw = Vec::new();
    for op in delta {
        match op {
            DeltaOp::CopyBlock(idx) => {
                raw.push(0u8);
                raw.extend_from_slice(&(*idx as u64).to_le_bytes());
            }
            DeltaOp::Literal(bytes) => {
                raw.push(1u8);
                raw.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
                raw.extend_from_slice(bytes);
            }
        }
    }
    zstd::encode_all(raw.as_slice(), ZSTD_LEVEL)
}

fn decode_delta_zstd(compressed: &[u8]) -> Result<Vec<DeltaOp>, std::io::Error> {
    let raw = zstd::decode_all(compressed)?;
    let mut ops = Vec::new();
    let mut i = 0usize;
    while i < raw.len() {
        let tag = raw[i];
        i += 1;
        match tag {
            0 => {
                let idx = u64::from_le_bytes(raw[i..i + 8].try_into().unwrap()) as usize;
                i += 8;
                ops.push(DeltaOp::CopyBlock(idx));
            }
            1 => {
                let len = u32::from_le_bytes(raw[i..i + 4].try_into().unwrap()) as usize;
                i += 4;
                ops.push(DeltaOp::Literal(raw[i..i + len].to_vec()));
                i += len;
            }
            _ => break,
        }
    }
    Ok(ops)
}

// =========================================================================
// KHỐI 2 [MỚI]: GIAO THỨC TCP — SERVER (RECEIVER)
// =========================================================================
async fn handle_client(mut stream: TcpStream, dst_root: PathBuf) -> Result<(), std::io::Error> {
    let op = stream.read_u8().await?;
    let path_len = stream.read_u32_le().await? as usize;
    let mut path_buf = vec![0u8; path_len];
    stream.read_exact(&mut path_buf).await?;
    let rel_path_str = String::from_utf8_lossy(&path_buf).to_string();
    let dst_path = dst_root.join(&rel_path_str);

    match op {
        OP_SYNC => {
            let t0 = Instant::now();
            // 1. Đọc file cũ (nếu có) và gửi danh sách chữ ký BlockSig cho Client
            let old_data = fs::read(&dst_path).unwrap_or_default();
            let sigs = build_signatures(&old_data, BLOCK_SIZE);

            stream.write_u32_le(sigs.len() as u32).await?;
            for sig in &sigs {
                stream.write_u64_le(sig.index as u64).await?;
                stream.write_u32_le(sig.weak).await?;
                stream.write_all(&sig.strong).await?;
            }
            stream.flush().await?;

            // 2. Nhận gói Delta nén Zstd từ Client
            let zstd_len = stream.read_u32_le().await? as usize;
            let mut zstd_packet = vec![0u8; zstd_len];
            stream.read_exact(&mut zstd_packet).await?;

            // 3. Giải nén, ghép file mới, ghi xuống đĩa & gửi mã blake3 ACK
            let delta = decode_delta_zstd(&zstd_packet)?;
            let reconstructed = apply_delta(&old_data, &delta, BLOCK_SIZE);

            if let Some(parent) = dst_path.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::write(&dst_path, &reconstructed)?;

            let hash = *blake3::hash(&reconstructed).as_bytes();
            stream.write_all(&hash).await?;
            stream.flush().await?;

            println!(
                "  [SERVER SYNC] {} | File={}B | Nhan Zstd={}B | {:.2}ms",
                rel_path_str,
                reconstructed.len(),
                zstd_len,
                t0.elapsed().as_secs_f64() * 1000.0
            );
        }
        OP_DELETE => {
            if dst_path.exists() {
                let _ = fs::remove_file(&dst_path);
                println!("  [SERVER DEL ] {}", rel_path_str);
            }
            stream.write_u8(1).await?;
            stream.flush().await?;
        }
        _ => {}
    }
    Ok(())
}

async fn run_server(addr: &str) -> Result<(), Box<dyn std::error::Error>> {
    fs::create_dir_all(DST_DIR)?;
    let dst_root = fs::canonicalize(DST_DIR)?;
    let listener = TcpListener::bind(addr).await?;

    println!(
        "[mini-rsync] SERVER dang lang nghe tai {} -> luu vao ./{}\n",
        addr, DST_DIR
    );

    loop {
        let (stream, _) = listener.accept().await?;
        let root_c = dst_root.clone();
        tokio::spawn(async move {
            if let Err(e) = handle_client(stream, root_c).await {
                eprintln!("  [SERVER ERR] {}", e);
            }
        });
    }
}

// =========================================================================
// KHỐI 3 [MỚI]: GIAO THỨC TCP — CLIENT (WATCHER + DIFFERENTIAL SENDER)
// =========================================================================
async fn send_sync(addr: &str, src_path: &Path, rel_path: &str) -> Result<(), Box<dyn std::error::Error>> {
    let t0 = Instant::now();
    let new_data = fs::read(src_path)?;
    let mut stream = TcpStream::connect(addr).await?;

    // 1. Gửi lệnh SYNC + đường dẫn tương đối
    stream.write_u8(OP_SYNC).await?;
    stream.write_u32_le(rel_path.len() as u32).await?;
    stream.write_all(rel_path.as_bytes()).await?;
    stream.flush().await?;

    // 2. Nhận danh sách chữ ký BlockSig của file cũ từ Server
    let sig_count = stream.read_u32_le().await? as usize;
    let mut old_sigs = Vec::with_capacity(sig_count);
    for _ in 0..sig_count {
        let index = stream.read_u64_le().await? as usize;
        let weak = stream.read_u32_le().await?;
        let mut strong = [0u8; 32];
        stream.read_exact(&mut strong).await?;
        old_sigs.push(BlockSig { index, weak, strong });
    }

    // 3. Tính Delta + Nén Zstd và gửi sang Server
    let delta = compute_delta(&old_sigs, &new_data, BLOCK_SIZE);
    let zstd_packet = encode_delta_zstd(&delta)?;

    stream.write_u32_le(zstd_packet.len() as u32).await?;
    stream.write_all(&zstd_packet).await?;
    stream.flush().await?;

    // 4. Đọc mã blake3 ACK từ Server để xác nhận khớp 100%
    let mut remote_hash = [0u8; 32];
    stream.read_exact(&mut remote_hash).await?;
    let local_hash = *blake3::hash(&new_data).as_bytes();

    println!(
        "  [CLIENT SYNC] {} | File={}B -> Gui Zstd={}B | ACK={} | {:.2}ms",
        rel_path,
        new_data.len(),
        zstd_packet.len(),
        remote_hash == local_hash,
        t0.elapsed().as_secs_f64() * 1000.0
    );
    Ok(())
}

async fn send_delete(addr: &str, rel_path: &str) -> Result<(), Box<dyn std::error::Error>> {
    let mut stream = TcpStream::connect(addr).await?;
    stream.write_u8(OP_DELETE).await?;
    stream.write_u32_le(rel_path.len() as u32).await?;
    stream.write_all(rel_path.as_bytes()).await?;
    stream.flush().await?;
    let _ = stream.read_u8().await?;
    println!("  [CLIENT DEL ] {}", rel_path);
    Ok(())
}

async fn run_client(addr: &str) -> Result<(), Box<dyn std::error::Error>> {
    fs::create_dir_all(SRC_DIR)?;
    let src_root = fs::canonicalize(SRC_DIR)?;

    let (tx, mut rx) = mpsc::unbounded_channel();
    let mut watcher = RecommendedWatcher::new(
        move |res| {
            let _ = tx.send(res);
        },
        Config::default(),
    )?;
    watcher.watch(&src_root, RecursiveMode::Recursive)?;

    println!(
        "[mini-rsync] CLIENT dang theo doi ./{} -> dong bo toi {}\n",
        SRC_DIR, addr
    );

    let mut last_seen: HashMap<PathBuf, Instant> = HashMap::new();

    while let Some(res) = rx.recv().await {
        let Ok(event) = res else { continue };
        let is_remove = matches!(event.kind, EventKind::Remove(_));
        let is_write = matches!(event.kind, EventKind::Create(_) | EventKind::Modify(_));
        if !is_remove && !is_write {
            continue;
        }

        for path in event.paths {
            if path.is_dir() {
                continue;
            }
            let now = Instant::now();
            if let Some(prev) = last_seen.get(&path) {
                if now.duration_since(*prev) < Duration::from_millis(DEBOUNCE_MS) {
                    continue;
                }
            }
            last_seen.insert(path.clone(), now);

            let Ok(rel) = path.strip_prefix(&src_root) else {
                continue;
            };
            // Chuẩn hóa dấu `/` để tương thích đa nền tảng Windows <-> Linux
            let rel_str = rel.to_string_lossy().replace('\\', "/");

            if is_remove {
                if let Err(e) = send_delete(addr, &rel_str).await {
                    eprintln!("  [CLIENT ERR] {}", e);
                }
            } else if let Err(e) = send_sync(addr, &path, &rel_str).await {
                eprintln!("  [CLIENT ERR] {}", e);
            }
        }
    }
    Ok(())
}

// =========================================================================
// KHỐI 4: MAIN — CHỌN CHẾ ĐỘ SERVER HOẶC CLIENT
// =========================================================================
#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = env::args().collect();
    let mode = args.get(1).map(|s| s.as_str()).unwrap_or("");
    let addr = args.get(2).map(|s| s.as_str()).unwrap_or(DEFAULT_ADDR);

    match mode {
        "server" => run_server(addr).await?,
        "client" => run_client(addr).await?,
        _ => {
            println!("Cach dung:");
            println!("  cargo run --release -- server [ip:port]   (mac dinh {})", DEFAULT_ADDR);
            println!("  cargo run --release -- client [ip:port]   (mac dinh {})", DEFAULT_ADDR);
        }
    }
    Ok(())
}

// 3. Chạy thử Bước 4 (mở 2 cửa sổ PowerShell trong mini-rsync):
// Terminal 1 (Server nhận file vào sync_dst):

// PowerShell


// cargo run --release -- server
// Terminal 2 (Client theo dõi sync_src và gửi qua TCP):

// PowerShell


// cargo run --release -- client
// Terminal 3 (Test sửa file trong sync_src):

// PowerShell


// 1..1000 | ForEach-Object { "LINE-${_}: du lieu thu nghiem mini-rsync tcp" } | Set-Content .\sync_src\net_test.txt
// Add-Content .\sync_src\net_test.txt "THEM 1 DONG MOI QUA MANG TCP"
// Bạn sẽ thấy Terminal 2 in ACK=true với gói Zstd chỉ vài chục/trăm byte ở lần sửa thứ 2, còn Terminal 1 nhận và ghép file xong trong chưa đầy 1–2ms.
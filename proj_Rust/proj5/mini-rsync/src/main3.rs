// Sang Bước 3 của mini-rsync: Đóng gói & nén Delta bằng zstd + Nối với notify Watcher để tự đồng bộ real-time (sync_src → sync_dst).

// Điểm mới ở Bước 3:
// Binary Framing + Nén zstd (encode_delta_zstd / decode_delta_zstd): Tự đóng gói danh sách DeltaOp thành luồng byte gọn (0u8 = CopyBlock, 1u8 = Literal) rồi nén trực tiếp bằng zstd (level 3) — không cần thêm crate serialize nặng.

// Nối thẳng với notify Watcher: Mỗi khi bạn tạo, sửa hoặc xóa bất kỳ file nào trong sync_src, chương trình tự tính Delta với bản cũ trong sync_dst, nén zstd, giải nén ghép lại sang sync_dst, và đối chiếu mã blake3 để đảm bảo khớp 100%.

use notify::{Config, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};

const SRC_DIR: &str = "sync_src";
const DST_DIR: &str = "sync_dst";
const BLOCK_SIZE: usize = 1024;
const DEBOUNCE_MS: u64 = 150;
const ZSTD_LEVEL: i32 = 3;

// =========================================================================
// KHỐI 1: ROLLING HASH (ADLER-32) & DIFFERENTIAL SYNC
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

// =========================================================================
// KHỐI 2 [MỚI]: BINARY FRAMING + NÉN / GIẢI NÉN ZSTD
// Định dạng:
//   - Tag 0u8 + idx (u64 LE)              => CopyBlock(idx)
//   - Tag 1u8 + len (u32 LE) + raw bytes  => Literal(bytes)
// =========================================================================
fn encode_delta_zstd(delta: &[DeltaOp]) -> Result<(usize, Vec<u8>), std::io::Error> {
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
    let raw_len = raw.len();
    let compressed = zstd::encode_all(raw.as_slice(), ZSTD_LEVEL)?;
    Ok((raw_len, compressed))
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
// KHỐI 3 [MỚI]: ĐỒNG BỘ 1 FILE (SRC -> DELTA + ZSTD -> DST)
// =========================================================================
fn sync_file(src_path: &Path, src_root: &Path, dst_root: &Path) {
    let Ok(rel_path) = src_path.strip_prefix(src_root) else {
        return;
    };
    let dst_path = dst_root.join(rel_path);

    let Ok(new_data) = fs::read(src_path) else {
        return;
    };
    let old_data = fs::read(&dst_path).unwrap_or_default();

    let t0 = Instant::now();
    let sigs = build_signatures(&old_data, BLOCK_SIZE);
    let delta = compute_delta(&sigs, &new_data, BLOCK_SIZE);

    let Ok((raw_delta_len, zstd_packet)) = encode_delta_zstd(&delta) else {
        eprintln!("  [ERR] Loi nen zstd: {:?}", rel_path);
        return;
    };

    // Giả lập phía Đích nhận gói `zstd_packet`, giải nén và ghép lại file mới
    let Ok(decoded_ops) = decode_delta_zstd(&zstd_packet) else {
        eprintln!("  [ERR] Loi giai nen zstd: {:?}", rel_path);
        return;
    };
    let reconstructed = apply_delta(&old_data, &decoded_ops, BLOCK_SIZE);

    if let Some(parent) = dst_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Err(e) = fs::write(&dst_path, &reconstructed) {
        eprintln!("  [ERR] Loi ghi {:?}: {}", dst_path, e);
        return;
    }

    let ok_hash = blake3::hash(&new_data) == blake3::hash(&reconstructed);
    println!(
        "  [SYNC] {:?} | File={}B | RawDelta={}B -> Zstd={}B | Match={} | {:.2}ms",
        rel_path,
        new_data.len(),
        raw_delta_len,
        zstd_packet.len(),
        ok_hash,
        t0.elapsed().as_secs_f64() * 1000.0
    );
}

fn remove_dst_file(src_path: &Path, src_root: &Path, dst_root: &Path) {
    let Ok(rel_path) = src_path.strip_prefix(src_root) else {
        return;
    };
    let dst_path = dst_root.join(rel_path);
    if dst_path.exists() && fs::remove_file(&dst_path).is_ok() {
        println!("  [DEL ] {:?} (da xoa o {})", rel_path, DST_DIR);
    }
}

// =========================================================================
// KHỐI 4: MAIN — REAL-TIME WATCHER (SRC -> DST)
// =========================================================================
fn main() -> Result<(), Box<dyn std::error::Error>> {
    fs::create_dir_all(SRC_DIR)?;
    fs::create_dir_all(DST_DIR)?;

    // Chuẩn hóa đường dẫn tuyệt đối để `strip_prefix` luôn khớp với đường dẫn từ `notify`
    let src_root = fs::canonicalize(SRC_DIR)?;
    let dst_root = fs::canonicalize(DST_DIR)?;

    let (tx, rx) = channel();
    let mut watcher = RecommendedWatcher::new(tx, Config::default())?;
    watcher.watch(&src_root, RecursiveMode::Recursive)?;

    println!(
        "[mini-rsync] Real-time Differential Sync + Zstd\n  - Nguon : {}\n  - Dich  : {}\n  - Bam Ctrl+C de dung\n",
        SRC_DIR, DST_DIR
    );

    let mut last_seen: HashMap<PathBuf, Instant> = HashMap::new();

    for res in rx {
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

            if is_remove {
                remove_dst_file(&path, &src_root, &dst_root);
            } else {
                sync_file(&path, &src_root, &dst_root);
            }
        }
    }

    Ok(())
}

// 3. Chạy thử Bước 3:
// Chạy watcher ở terminal hiện tại:

// PowerShell

// cargo run --release
// Mở một cửa sổ PowerShell khác trong thư mục mini-rsync, tạo 1 file lớn rồi sửa thêm 1 dòng cuối để xem kích thước gói Zstd:

// PowerShell

// 1..1000 | ForEach-Object { "LINE-${_}: du lieu thu nghiem mini-rsync zstd" } | Set-Content .\sync_src\data.txt
// Add-Content .\sync_src\data.txt "DONG MOI THEM VAO CUOI FILE"

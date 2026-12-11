// Sang Bước 2 của mini-rsync: Thuật toán Rolling Hash (Adler-32) + Strong Hash (blake3) để tính Delta (Differential Sync).

// Nguyên lý hoạt động (giống rsync thật):
// Phía Đích (file cũ) chia file thành các block cố định (vd: BLOCK_SIZE = 1024 bytes) và tính 2 chữ ký cho mỗi block:
// Weak Hash (Rolling Adler-32): tính lại trong $O(1)$ khi trượt cửa sổ từng 1 byte.
// Strong Hash (blake3): chỉ chạy khi Weak Hash trùng khớp, đảm bảo không có va chạm hash.

// Phía Nguồn (file mới) trượt cửa sổ 1 byte qua toàn bộ file mới:

// Nếu khớp block cũ → ghi lệnh CopyBlock(index) (chỉ tốn vài byte).
// Nếu không khớp → gom byte thay đổi vào Literal(bytes) rồi trượt cửa sổ thêm 1 byte.
// Kể cả khi bạn chèn thêm dữ liệu vào đầu hoặc giữa file làm lệch toàn bộ offset phía sau, Rolling Hash vẫn bắt lại được tất cả các block cũ không đổi.

use std::collections::HashMap;
use std::time::Instant;

const BLOCK_SIZE: usize = 1024; // Kích thước mỗi block 1KB

// =========================================================================
// KHỐI 1: ROLLING HASH (ADLER-32 RSYNC-STYLE) — TRƯỢT CỬA SỔ TRONG O(1)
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

    // Trượt cửa sổ sang phải 1 byte: bỏ `out_byte` ở đầu, thêm `in_byte` ở cuối trong O(1)
    fn roll(&mut self, out_byte: u8, in_byte: u8) {
        let out_u = out_byte as u32;
        let in_u = in_byte as u32;

        self.a = (self.a + Self::MOD - out_u + in_u) % Self::MOD;
        // Trừ đóng góp của `out_byte` (đã cộng `window_len` lần vào `b`) và trừ 1 (do a khởi đầu = 1)
        let sub = (self.window_len * out_u + 1) % Self::MOD;
        self.b = (self.b + Self::MOD - sub + self.a) % Self::MOD;
    }
}

// =========================================================================
// KHỐI 2: CHỮ KÝ BLOCK & CẤU TRÚC GÓI DELTA
// =========================================================================
#[derive(Debug, Clone)]
struct BlockSig {
    index: usize,
    weak: u32,
    strong: [u8; 32],
}

#[derive(Debug)]
enum DeltaOp {
    CopyBlock(usize), // Tái sử dụng block số `index` từ file cũ
    Literal(Vec<u8>), // Dữ liệu byte mới/thay đổi cần gửi qua mạng
}

// Tạo danh sách chữ ký cho file cũ (mỗi block 1KB -> 1 weak hash + 1 blake3 hash)
fn build_signatures(old_data: &[u8], block_size: usize) -> Vec<BlockSig> {
    old_data
        .chunks(block_size)
        .enumerate()
        .map(|(index, chunk)| {
            let weak = RollingHash::new(chunk).digest();
            let strong = *blake3::hash(chunk).as_bytes();
            BlockSig {
                index,
                weak,
                strong,
            }
        })
        .collect()
}

// Tính Delta giữa chữ ký file cũ và nội dung file mới
fn compute_delta(old_sigs: &[BlockSig], new_data: &[u8], block_size: usize) -> Vec<DeltaOp> {
    // Gom các block theo weak hash để tra cứu nhanh trong O(1)
    let mut lookup: HashMap<u32, Vec<&BlockSig>> = HashMap::new();
    for sig in old_sigs {
        lookup.entry(sig.weak).or_default().push(sig);
    }

    let mut ops: Vec<DeltaOp> = Vec::new();
    let mut literal_buf: Vec<u8> = Vec::new();
    let mut pos = 0usize;

    let flush_literal = |ops: &mut Vec<DeltaOp>, buf: &mut Vec<u8>| {
        if !buf.is_empty() {
            ops.push(DeltaOp::Literal(std::mem::take(buf)));
        }
    };

    let mut roller: Option<RollingHash> = None;

    while pos + block_size <= new_data.len() {
        let window = &new_data[pos..pos + block_size];

        // Khởi tạo RollingHash nếu vừa nhảy cóc (sau khi match block) hoặc ở đầu file
        let weak = match roller.as_mut() {
            Some(r) => r.digest(),
            None => {
                let r = RollingHash::new(window);
                let d = r.digest();
                roller = Some(r);
                d
            }
        };

        // Kiểm tra xem weak hash có trong file cũ không -> nếu có mới tính blake3 xác nhận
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
            roller = None; // Reset roller vì nhảy cóc cả 1 block
        } else {
            // Không khớp: đẩy 1 byte vào literal và trượt cửa sổ sang phải 1 byte
            literal_buf.push(new_data[pos]);
            if pos + block_size < new_data.len() {
                if let Some(r) = roller.as_mut() {
                    r.roll(new_data[pos], new_data[pos + block_size]);
                }
            }
            pos += 1;
        }
    }

    // Gom nốt các byte dư ở cuối file (nhỏ hơn `block_size`)
    if pos < new_data.len() {
        literal_buf.extend_from_slice(&new_data[pos..]);
    }
    flush_literal(&mut ops, &mut literal_buf);

    ops
}

// Phía Đích ghép file cũ + gói Delta -> tái tạo file mới
fn apply_delta(old_data: &[u8], delta: &[DeltaOp], block_size: usize) -> Vec<u8> {
    let mut output = Vec::new();
    for op in delta {
        match op {
            DeltaOp::CopyBlock(idx) => {
                let start = idx * block_size;
                let end = (start + block_size).min(old_data.len());
                output.extend_from_slice(&old_data[start..end]);
            }
            DeltaOp::Literal(bytes) => {
                output.extend_from_slice(bytes);
            }
        }
    }
    output
}

// =========================================================================
// KHỐI 3: MAIN — BENCHMARK & KIỂM CHỨNG BYTE-BY-BYTE
// =========================================================================
fn main() {
    // 1. Tạo file cũ giả lập ~50KB (50 dòng khác nhau lặp có đánh số để tránh trùng block)
    let mut old_data = Vec::new();
    for i in 0..1000 {
        old_data.extend_from_slice(
            format!(
                "LINE-{:04}: du lieu goc he thong mini-rsync block test\n",
                i
            )
            .as_bytes(),
        );
    }

    // 2. Tạo file mới: CHÈN thêm 1 đoạn text 137 byte vào GIỮA file (làm lệch toàn bộ offset phía sau)
    let split_at = old_data.len() / 2;
    let mut new_data = Vec::with_capacity(old_data.len() + 200);
    new_data.extend_from_slice(&old_data[..split_at]);
    new_data.extend_from_slice(b"=== [CHEN MOI O GIUA FILE: Rolling Hash se tu dong bat lai toan bo block phia sau!] ===\n");
    new_data.extend_from_slice(&old_data[split_at..]);

    let t0 = Instant::now();
    let sigs = build_signatures(&old_data, BLOCK_SIZE);
    let delta = compute_delta(&sigs, &new_data, BLOCK_SIZE);
    let reconstructed = apply_delta(&old_data, &delta, BLOCK_SIZE);
    let elapsed = t0.elapsed();

    let mut copy_blocks = 0usize;
    let mut literal_bytes = 0usize;
    for op in &delta {
        match op {
            DeltaOp::CopyBlock(_) => copy_blocks += 1,
            DeltaOp::Literal(b) => literal_bytes += b.len(),
        }
    }

    let saved_pct = (1.0 - (literal_bytes as f64 / new_data.len() as f64)) * 100.0;

    println!(
        "[mini-rsync] Differential Sync (Block={} bytes)",
        BLOCK_SIZE
    );
    println!(
        "  - File cu         : {} bytes ({} blocks)",
        old_data.len(),
        sigs.len()
    );
    println!("  - File moi        : {} bytes", new_data.len());
    println!(
        "  - CopyBlock       : {} blocks (tai su dung tu file cu)",
        copy_blocks
    );
    println!(
        "  - Literal can gui : {} bytes (tiet kiem {:.2}% bang thong)",
        literal_bytes, saved_pct
    );
    println!("  - Khop 100% byte  : {}", reconstructed == new_data);
    println!(
        "  - Thoi gian xu ly : {:.2} ms",
        elapsed.as_secs_f64() * 1000.0
    );
}

// 3. Chạy thử Bước 2:
// PowerShell

// cargo run --release
// Chạy xong báo mình kết quả (đặc biệt là dòng Khop 100% byte: true và % băng thông tiết kiệm)

// Sang Bước 2 (bước cuối của gguf-inspector-loader): tự cài đặt hàm chuyển đổi f16 -> f32 chuẩn IEEE 754 và giải lượng tử (Dequantize) thuần Rust cho Q8_0 và Q4_0, đọc thẳng trọng số từ vùng nhớ mmap zero-copy.

// Trước khi đọc code, bạn chỉ cần nắm 2 cấu trúc nhị phân của GGML:

// Block Q8_0 (34 bytes $\rightarrow$ 32 số f32):
// 2 bytes đầu: hệ số scale d (f16, little-endian).
// 32 bytes tiếp theo: 32 số nguyên có dấu i8 ($q_0 \dots q_{31}$).
// Giải lượng tử: $w_i = d \times q_i$.
// Block Q4_0 (18 bytes $\rightarrow$ 32 số f32):
// 2 bytes đầu: hệ số scale d (f16, little-endian).
// 16 bytes tiếp theo: mỗi byte qs[j] chứa 2 số 4-bit (nibble thấp qs[j] & 0x0F cho phần tử j, nibble cao qs[j] >> 4 cho phần tử j + 16), trừ offset 8 để đưa về dải [-8, 7].
// Giải lượng tử: $w_j = d \times (q_{\text{low}} - 8)$ và $w_{j+16} = d \times (q_{\text{high}} - 8)$.

use memmap2::Mmap;
use std::collections::HashMap;
use std::fs::File;
use std::io::{self, Write};
use std::path::Path;
use std::time::Instant;

// =========================================================================
// PHẦN 1: ĐẶC TẢ GGUF v3 & CẤU TRÚC DỮ LIỆU
// =========================================================================
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum GgmlType {
    F32 = 0,
    F16 = 1,
    Q4_0 = 2,
    Q8_0 = 8,
    Unknown(u32),
}

impl From<u32> for GgmlType {
    fn from(v: u32) -> Self {
        match v {
            0 => Self::F32,
            1 => Self::F16,
            2 => Self::Q4_0,
            8 => Self::Q8_0,
            other => Self::Unknown(other),
        }
    }
}

#[derive(Debug, Clone)]
pub enum MetadataValue {
    Uint8(u8),
    Int8(i8),
    Uint16(u16),
    Int16(i16),
    Uint32(u32),
    Int32(i32),
    Float32(f32),
    Bool(bool),
    String(String),
    Array(Vec<String>),
    Uint64(u64),
    Int64(i64),
    Float64(f64),
}

#[derive(Debug, Clone)]
pub struct TensorInfo {
    pub name: String,
    pub dims: Vec<u64>,
    pub ggml_type: GgmlType,
    pub offset: u64,
}

impl TensorInfo {
    pub fn num_elements(&self) -> usize {
        self.dims.iter().map(|&d| d as usize).product()
    }
}

#[derive(Debug)]
pub struct GgufFileInfo {
    pub version: u32,
    pub tensor_count: u64,
    pub metadata_kv_count: u64,
    pub metadata: HashMap<String, MetadataValue>,
    pub tensors: Vec<TensorInfo>,
    pub data_offset: usize,
}

// =========================================================================
// PHẦN 2: [M] CHUYỂN ĐỔI IEEE 754 `f16 -> f32` THUẦN RUST (KHÔNG CẦN CRATE)
// =========================================================================
fn f16_to_f32(bits: u16) -> f32 {
    let sign = ((bits >> 15) & 0x01) as u32;
    let exp = ((bits >> 10) & 0x1F) as u32;
    let mant = (bits & 0x03FF) as u32;

    let f32_bits = if exp == 0 {
        if mant == 0 {
            sign << 31 // +/- 0.0
        } else {
            // Subnormal f16 -> chuẩn hóa sang normal f32
            let mut m = mant;
            let mut e = 127u32 - 14;
            while (m & 0x0400) == 0 {
                m <<= 1;
                e -= 1;
            }
            m &= 0x03FF;
            (sign << 31) | (e << 23) | (m << 13)
        }
    } else if exp == 31 {
        // Infinity hoặc NaN
        (sign << 31) | (0xFF << 23) | (mant << 13)
    } else {
        // Số bình thường: bias f16 = 15, bias f32 = 127 -> chênh lệch +112
        (sign << 31) | ((exp + 112) << 23) | (mant << 13)
    };

    f32::from_bits(f32_bits)
}

// =========================================================================
// PHẦN 3: [M] GIẢI LƯỢNG TỬ (DEQUANTIZE) `Q8_0` & `Q4_0` TRỰC TIẾP TỪ MMAP
// =========================================================================
pub fn dequantize_q8_0(raw: &[u8], num_elements: usize) -> Result<Vec<f32>, String> {
    const BLOCK_ELEMS: usize = 32;
    const BLOCK_BYTES: usize = 34; // 2 bytes (f16 scale) + 32 bytes (i8 quants)

    let num_blocks = num_elements / BLOCK_ELEMS;
    if raw.len() < num_blocks * BLOCK_BYTES {
        return Err("Du lieu Q8_0 khong du byte".into());
    }

    let mut out = Vec::with_capacity(num_elements);
    for b in 0..num_blocks {
        let block = &raw[b * BLOCK_BYTES..(b + 1) * BLOCK_BYTES];
        let d = f16_to_f32(u16::from_le_bytes([block[0], block[1]]));
        for &q_byte in &block[2..34] {
            out.push(d * (q_byte as i8) as f32);
        }
    }
    Ok(out)
}

pub fn dequantize_q4_0(raw: &[u8], num_elements: usize) -> Result<Vec<f32>, String> {
    const BLOCK_ELEMS: usize = 32;
    const BLOCK_BYTES: usize = 18; // 2 bytes (f16 scale) + 16 bytes (32 nibbles)

    let num_blocks = num_elements / BLOCK_ELEMS;
    if raw.len() < num_blocks * BLOCK_BYTES {
        return Err("Du lieu Q4_0 khong du byte".into());
    }

    let mut out = vec![0.0f32; num_elements];
    for b in 0..num_blocks {
        let block = &raw[b * BLOCK_BYTES..(b + 1) * BLOCK_BYTES];
        let d = f16_to_f32(u16::from_le_bytes([block[0], block[1]]));
        let qs = &block[2..18];
        let base = b * BLOCK_ELEMS;

        // Chuẩn bố cục GGML Q4_0:
        // - Nibble thấp (bits 0..3) -> 16 phần tử đầu (0..15)
        // - Nibble cao  (bits 4..7) -> 16 phần tử sau (16..31)
        for j in 0..16 {
            let low = (qs[j] & 0x0F) as i32 - 8;
            let high = (qs[j] >> 4) as i32 - 8;
            out[base + j] = d * low as f32;
            out[base + j + 16] = d * high as f32;
        }
    }
    Ok(out)
}

// Đọc & giải mã 1 Tensor bất kỳ trực tiếp từ lát cắt `mmap` (Zero-Copy)
pub fn load_tensor_f32(
    mmap: &[u8],
    info: &GgufFileInfo,
    tensor: &TensorInfo,
) -> Result<Vec<f32>, String> {
    let start = info.data_offset + tensor.offset as usize;
    if start >= mmap.len() {
        return Err(format!(
            "Offset vuot qua kich thuoc file cho '{}'",
            tensor.name
        ));
    }
    let slice = &mmap[start..];
    let n = tensor.num_elements();

    match tensor.ggml_type {
        GgmlType::Q8_0 => dequantize_q8_0(slice, n),
        GgmlType::Q4_0 => dequantize_q4_0(slice, n),
        GgmlType::F32 => {
            if slice.len() < n * 4 {
                return Err("Du lieu F32 khong du byte".into());
            }
            Ok((0..n)
                .map(|i| f32::from_le_bytes(slice[i * 4..(i + 1) * 4].try_into().unwrap()))
                .collect())
        }
        other => Err(format!("Chua ho tro dequantize kieu {other:?}")),
    }
}

// =========================================================================
// PHẦN 4: BINARY READER & GGUF PARSER (GIỮ NGUYÊN TỪ BƯỚC 1)
// =========================================================================
struct BinaryReader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> BinaryReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }
    fn read_bytes(&mut self, len: usize) -> Result<&'a [u8], String> {
        if self.pos + len > self.data.len() {
            return Err(format!("EOF tai offset {}", self.pos));
        }
        let s = &self.data[self.pos..self.pos + len];
        self.pos += len;
        Ok(s)
    }
    fn read_u8(&mut self) -> Result<u8, String> {
        Ok(self.read_bytes(1)?[0])
    }
    fn read_u16(&mut self) -> Result<u16, String> {
        Ok(u16::from_le_bytes(self.read_bytes(2)?.try_into().unwrap()))
    }
    fn read_u32(&mut self) -> Result<u32, String> {
        Ok(u32::from_le_bytes(self.read_bytes(4)?.try_into().unwrap()))
    }
    fn read_i32(&mut self) -> Result<i32, String> {
        Ok(i32::from_le_bytes(self.read_bytes(4)?.try_into().unwrap()))
    }
    fn read_u64(&mut self) -> Result<u64, String> {
        Ok(u64::from_le_bytes(self.read_bytes(8)?.try_into().unwrap()))
    }
    fn read_i64(&mut self) -> Result<i64, String> {
        Ok(i64::from_le_bytes(self.read_bytes(8)?.try_into().unwrap()))
    }
    fn read_f32(&mut self) -> Result<f32, String> {
        Ok(f32::from_le_bytes(self.read_bytes(4)?.try_into().unwrap()))
    }
    fn read_f64(&mut self) -> Result<f64, String> {
        Ok(f64::from_le_bytes(self.read_bytes(8)?.try_into().unwrap()))
    }
    fn read_string(&mut self) -> Result<String, String> {
        let len = self.read_u64()? as usize;
        Ok(String::from_utf8_lossy(self.read_bytes(len)?).into_owned())
    }
    fn read_metadata_value(&mut self, vt: u32) -> Result<MetadataValue, String> {
        match vt {
            0 => Ok(MetadataValue::Uint8(self.read_u8()?)),
            1 => Ok(MetadataValue::Int8(self.read_u8()? as i8)),
            2 => Ok(MetadataValue::Uint16(self.read_u16()?)),
            3 => Ok(MetadataValue::Int16(self.read_u16()? as i16)),
            4 => Ok(MetadataValue::Uint32(self.read_u32()?)),
            5 => Ok(MetadataValue::Int32(self.read_i32()?)),
            6 => Ok(MetadataValue::Float32(self.read_f32()?)),
            7 => Ok(MetadataValue::Bool(self.read_u8()? != 0)),
            8 => Ok(MetadataValue::String(self.read_string()?)),
            9 => {
                let elem_type = self.read_u32()?;
                let count = self.read_u64()? as usize;
                let mut preview = Vec::new();
                for i in 0..count {
                    let v = self.read_metadata_value(elem_type)?;
                    if i < 3 {
                        preview.push(format!("{v:?}"));
                    }
                }
                Ok(MetadataValue::Array(preview))
            }
            10 => Ok(MetadataValue::Uint64(self.read_u64()?)),
            11 => Ok(MetadataValue::Int64(self.read_i64()?)),
            12 => Ok(MetadataValue::Float64(self.read_f64()?)),
            other => Err(format!("Kieu metadata khong ho tro: {other}")),
        }
    }
}

pub fn parse_gguf(data: &[u8]) -> Result<GgufFileInfo, String> {
    let mut r = BinaryReader::new(data);
    if r.read_bytes(4)? != b"GGUF" {
        return Err("Khong phai file GGUF".into());
    }
    let version = r.read_u32()?;
    let tensor_count = r.read_u64()?;
    let metadata_kv_count = r.read_u64()?;

    let mut metadata = HashMap::with_capacity(metadata_kv_count as usize);
    for _ in 0..metadata_kv_count {
        let key = r.read_string()?;
        let vt = r.read_u32()?;
        metadata.insert(key, r.read_metadata_value(vt)?);
    }

    let mut tensors = Vec::with_capacity(tensor_count as usize);
    for _ in 0..tensor_count {
        let name = r.read_string()?;
        let n_dims = r.read_u32()? as usize;
        let mut dims = Vec::with_capacity(n_dims);
        for _ in 0..n_dims {
            dims.push(r.read_u64()?);
        }
        let ggml_type = GgmlType::from(r.read_u32()?);
        let offset = r.read_u64()?;
        tensors.push(TensorInfo {
            name,
            dims,
            ggml_type,
            offset,
        });
    }

    let alignment = 32usize;
    let data_offset = (r.pos + alignment - 1) / alignment * alignment;

    Ok(GgufFileInfo {
        version,
        tensor_count,
        metadata_kv_count,
        metadata,
        tensors,
        data_offset,
    })
}

// =========================================================================
// PHẦN 5: TẠO FILE `sample_model.gguf` VỚI DỮ LIỆU Q8_0 & Q4_0 THẬT
// =========================================================================
fn write_gguf_str(buf: &mut Vec<u8>, s: &str) {
    buf.extend_from_slice(&(s.len() as u64).to_le_bytes());
    buf.extend_from_slice(s.as_bytes());
}

fn create_sample_gguf_with_weights(path: &str) -> io::Result<()> {
    let mut buf = Vec::new();
    buf.extend_from_slice(b"GGUF");
    buf.extend_from_slice(&3u32.to_le_bytes());
    buf.extend_from_slice(&2u64.to_le_bytes());
    buf.extend_from_slice(&2u64.to_le_bytes());

    // Metadata
    write_gguf_str(&mut buf, "general.architecture");
    buf.extend_from_slice(&8u32.to_le_bytes());
    write_gguf_str(&mut buf, "qwen2");

    write_gguf_str(&mut buf, "qwen2.block_count");
    buf.extend_from_slice(&4u32.to_le_bytes());
    buf.extend_from_slice(&24u32.to_le_bytes());

    // Tensor 1: Q8_0 (32 phần tử, offset = 0)
    write_gguf_str(&mut buf, "blk.0.attn_q.weight");
    buf.extend_from_slice(&1u32.to_le_bytes());
    buf.extend_from_slice(&32u64.to_le_bytes());
    buf.extend_from_slice(&8u32.to_le_bytes()); // Q8_0
    buf.extend_from_slice(&0u64.to_le_bytes());

    // Tensor 2: Q4_0 (32 phần tử, offset = 64 để căn chỉnh đẹp)
    write_gguf_str(&mut buf, "blk.0.ffn_gate.weight");
    buf.extend_from_slice(&1u32.to_le_bytes());
    buf.extend_from_slice(&32u64.to_le_bytes());
    buf.extend_from_slice(&2u32.to_le_bytes()); // Q4_0
    buf.extend_from_slice(&64u64.to_le_bytes());

    // Căn chỉnh 32 bytes tới `data_offset`
    while buf.len() % 32 != 0 {
        buf.push(0);
    }
    let data_start = buf.len();

    // --- Nhồi 1 block Q8_0 thật (34 bytes) ---
    // Scale d = 0.25 trong IEEE 754 f16 = 0x3400
    buf.extend_from_slice(&0x3400u16.to_le_bytes());
    // 32 giá trị i8: [-16, -15, ..., 0, ..., 15] -> sau dequantize = [-4.00, -3.75, ..., +3.75]
    for i in 0..32i8 {
        buf.push((i - 16) as u8);
    }

    // Đệm lên đúng offset 64 cho Tensor 2
    buf.resize(data_start + 64, 0);

    // --- Nhồi 1 block Q4_0 thật (18 bytes) ---
    // Scale d = 0.5 trong IEEE 754 f16 = 0x3800
    buf.extend_from_slice(&0x3800u16.to_le_bytes());
    // 16 bytes: low nibble = 0..15 (sau -8 -> -8..7), high nibble = 15..0 (sau -8 -> 7..-8)
    for j in 0..16u8 {
        let low = j & 0x0F;
        let high = (15 - j) & 0x0F;
        buf.push(low | (high << 4));
    }

    let mut file = File::create(path)?;
    file.write_all(&buf)?;
    Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "sample_model.gguf".to_string());

    // Luôn ghi lại file mẫu nếu dùng đường dẫn mặc định để có sẵn block Q8_0 / Q4_0 thật
    if path == "sample_model.gguf" {
        create_sample_gguf_with_weights(&path)?;
    }

    println!("================ GGUF-INSPECTOR-LOADER (STEP 2: DEQUANTIZE) ================");
    let t0 = Instant::now();
    let file = File::open(&path)?;
    let mmap = unsafe { Mmap::map(&file)? };
    let info = parse_gguf(&mmap)?;

    println!(
        "[MMAP] Parsed '{}' (GGUF v{}, {} tensors) trong {:.3} ms",
        path,
        info.version,
        info.tensor_count,
        t0.elapsed().as_secs_f64() * 1000.0
    );
    println!("----------------------------------------------------------------------------");

    // Giải lượng tử và kiểm chứng các tensor Q8_0 / Q4_0 / F32 đầu tiên
    for tensor in info.tensors.iter().take(5) {
        let t_dq = Instant::now();
        match load_tensor_f32(&mmap, &info, tensor) {
            Ok(weights) => {
                let preview: Vec<String> =
                    weights.iter().take(8).map(|v| format!("{v:+.2}")).collect();
                let tail: Vec<String> = weights
                    .iter()
                    .rev()
                    .take(4)
                    .rev()
                    .map(|v| format!("{v:+.2}"))
                    .collect();
                println!(
                    "Tensor: {:<24} | {:?} | {} elems | {:.3} ms",
                    tensor.name,
                    tensor.ggml_type,
                    weights.len(),
                    t_dq.elapsed().as_secs_f64() * 1000.0
                );
                println!("  First 8 : [{}]", preview.join(", "));
                println!("  Last  4 : [{}]", tail.join(", "));
            }
            Err(e) => {
                println!(
                    "Tensor: {:<24} | {:?} | Bo qua ({e})",
                    tensor.name, tensor.ggml_type
                );
            }
        }
    }
    println!("============================================================================");
    Ok(())
}

// 3. Chạy và kiểm chứng trên PowerShell
// cargo run --release

// Bạn sẽ thấy blk.0.attn_q.weight (Q8_0, scale 0.25) giải mã chuẩn xác ra [-4.00, -3.75, -3.50, ..., +3.75] và blk.0.ffn_gate.weight (Q4_0, scale 0.5) giải mã đúng 32 giá trị từ 16 byte nibble. Nếu máy bạn có sẵn file .gguf thật (từ Ollama hoặc Hugging Face), bạn cũng có thể truyền trực tiếp: cargo run --release -- "C:\path\to\model.gguf".

use memmap2::Mmap;
use std::collections::HashMap;
use std::fs::File;
use std::io::{self, Write};
use std::path::Path;
use std::time::Instant;

// =========================================================================
// PHẦN 1: CÁC MÃ KIỂU DỮ LIỆU CHUẨN TRONG ĐẶC TẢ GGUF v3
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
    Array(Vec<String>), // Tóm tắt phần tử để in gọn trên console
    Uint64(u64),
    Int64(i64),
    Float64(f64),
}

#[derive(Debug, Clone)]
pub struct TensorInfo {
    pub name: String,
    pub dims: Vec<u64>,
    pub ggml_type: GgmlType,
    pub offset: u64, // Offset tính từ đầu vùng `tensor_data`
}

#[derive(Debug)]
pub struct GgufFileInfo {
    pub version: u32,
    pub tensor_count: u64,
    pub metadata_kv_count: u64,
    pub metadata: HashMap<String, MetadataValue>,
    pub tensors: Vec<TensorInfo>,
    pub data_offset: usize, // Vị trí byte bắt đầu vùng `tensor_data` trong file
}

// =========================================================================
// PHẦN 2: CON TRỎ ĐỌC NHỊ PHÂN ZERO-COPY (LITTLE-ENDIAN) TRÊN SLICE `&[u8]`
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
            return Err(format!("EOF tai offset {} (can {len} bytes)", self.pos));
        }
        let slice = &self.data[self.pos..self.pos + len];
        self.pos += len;
        Ok(slice)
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

    // Chuỗi trong GGUF: u64 độ dài + các byte UTF-8 (KHÔNG có null terminator)
    fn read_string(&mut self) -> Result<String, String> {
        let len = self.read_u64()? as usize;
        let bytes = self.read_bytes(len)?;
        Ok(String::from_utf8_lossy(bytes).into_owned())
    }

    fn read_metadata_value(&mut self, value_type: u32) -> Result<MetadataValue, String> {
        match value_type {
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
                // ARRAY: [elem_type: u32][count: u64][elements...]
                let elem_type = self.read_u32()?;
                let count = self.read_u64()? as usize;
                let mut preview = Vec::new();
                for i in 0..count {
                    let v = self.read_metadata_value(elem_type)?;
                    if i < 3 {
                        preview.push(format!("{v:?}"));
                    }
                }
                if count > 3 {
                    preview.push(format!("... ({count} items)"));
                }
                Ok(MetadataValue::Array(preview))
            }
            10 => Ok(MetadataValue::Uint64(self.read_u64()?)),
            11 => Ok(MetadataValue::Int64(self.read_i64()?)),
            12 => Ok(MetadataValue::Float64(self.read_f64()?)),
            other => Err(format!("Kieu metadata GGUF khong ho tro: {other}")),
        }
    }
}

// =========================================================================
// PHẦN 3: HÀM PARSE TOÀN BỘ HEADER, METADATA & TENSOR INFO TỪ `&[u8]`
// =========================================================================
pub fn parse_gguf(data: &[u8]) -> Result<GgufFileInfo, String> {
    let mut r = BinaryReader::new(data);

    // 1. Kiểm tra Magic Bytes "GGUF"
    let magic = r.read_bytes(4)?;
    if magic != b"GGUF" {
        return Err(format!("Khong phai file GGUF (magic = {magic:?})"));
    }

    let version = r.read_u32()?;
    let tensor_count = r.read_u64()?;
    let metadata_kv_count = r.read_u64()?;

    // 2. Đọc toàn bộ Metadata KV
    let mut metadata = HashMap::with_capacity(metadata_kv_count as usize);
    for _ in 0..metadata_kv_count {
        let key = r.read_string()?;
        let val_type = r.read_u32()?;
        let val = r.read_metadata_value(val_type)?;
        metadata.insert(key, val);
    }

    // 3. Đọc bảng mô tả các Tensor (TensorInfo)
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

    // 4. Căn chỉnh vùng dữ liệu tensor (alignment mặc định của GGUF là 32 bytes)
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
// PHẦN 4: TẠO FILE `sample_model.gguf` CHUẨN V3 ĐỂ KIỂM CHỨNG NGAY
// (Gồm 4 metadata keys + 2 tensor infos: Q8_0 và Q4_0)
// =========================================================================
fn write_gguf_str(buf: &mut Vec<u8>, s: &str) {
    buf.extend_from_slice(&(s.len() as u64).to_le_bytes());
    buf.extend_from_slice(s.as_bytes());
}

fn create_sample_gguf(path: &str) -> io::Result<()> {
    let mut buf = Vec::new();

    // Header
    buf.extend_from_slice(b"GGUF");
    buf.extend_from_slice(&3u32.to_le_bytes()); // version 3
    buf.extend_from_slice(&2u64.to_le_bytes()); // 2 tensors
    buf.extend_from_slice(&4u64.to_le_bytes()); // 4 metadata KVs

    // KV 1: general.architecture = "qwen2" (String = type 8)
    write_gguf_str(&mut buf, "general.architecture");
    buf.extend_from_slice(&8u32.to_le_bytes());
    write_gguf_str(&mut buf, "qwen2");

    // KV 2: qwen2.block_count = 24 (Uint32 = type 4)
    write_gguf_str(&mut buf, "qwen2.block_count");
    buf.extend_from_slice(&4u32.to_le_bytes());
    buf.extend_from_slice(&24u32.to_le_bytes());

    // KV 3: qwen2.context_length = 32768 (Uint32 = type 4)
    write_gguf_str(&mut buf, "qwen2.context_length");
    buf.extend_from_slice(&4u32.to_le_bytes());
    buf.extend_from_slice(&32768u32.to_le_bytes());

    // KV 4: general.quantization_version = 2 (Uint32 = type 4)
    write_gguf_str(&mut buf, "general.quantization_version");
    buf.extend_from_slice(&4u32.to_le_bytes());
    buf.extend_from_slice(&2u32.to_le_bytes());

    // Tensor 1: "blk.0.attn_q.weight" | dims=[32] | Q8_0 (type 8) | offset=0
    write_gguf_str(&mut buf, "blk.0.attn_q.weight");
    buf.extend_from_slice(&1u32.to_le_bytes()); // n_dims = 1
    buf.extend_from_slice(&32u64.to_le_bytes());
    buf.extend_from_slice(&8u32.to_le_bytes()); // Q8_0
    buf.extend_from_slice(&0u64.to_le_bytes()); // offset = 0

    // Tensor 2: "blk.0.ffn_gate.weight" | dims=[32] | Q4_0 (type 2) | offset=64
    write_gguf_str(&mut buf, "blk.0.ffn_gate.weight");
    buf.extend_from_slice(&1u32.to_le_bytes()); // n_dims = 1
    buf.extend_from_slice(&32u64.to_le_bytes());
    buf.extend_from_slice(&2u32.to_le_bytes()); // Q4_0
    buf.extend_from_slice(&64u64.to_le_bytes()); // offset = 64

    // Căn chỉnh 32 bytes rồi thêm vùng dummy data (sẽ nhồi block Q8_0/Q4_0 thật ở Bước 2)
    while buf.len() % 32 != 0 {
        buf.push(0);
    }
    buf.resize(buf.len() + 128, 0);

    let mut file = File::create(path)?;
    file.write_all(&buf)?;
    Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Cho phép truyền đường dẫn file `.gguf` thật qua tham số dòng lệnh: `cargo run -- model.gguf`
    let path = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "sample_model.gguf".to_string());

    if path == "sample_model.gguf" && !Path::new(&path).exists() {
        create_sample_gguf(&path)?;
    }

    println!("================ GGUF-INSPECTOR-LOADER (STEP 1) ================");
    let t0 = Instant::now();

    // Ánh xạ file trực tiếp vào không gian địa chỉ ảo (Zero-Copy mmap)
    let file = File::open(&path)?;
    let mmap = unsafe { Mmap::map(&file)? };
    let info = parse_gguf(&mmap)?;

    println!(
        "[MMAP] Doc file '{}' ({} bytes) trong {:.3} ms",
        path,
        mmap.len(),
        t0.elapsed().as_secs_f64() * 1000.0
    );
    println!(
        "Header: GGUF v{} | tensors = {} | metadata_kv = {} | data_offset = {}",
        info.version, info.tensor_count, info.metadata_kv_count, info.data_offset
    );

    println!("\n[METADATA]");
    let mut keys: Vec<&String> = info.metadata.keys().collect();
    keys.sort();
    for k in keys {
        println!("  {:<32} = {:?}", k, info.metadata[k]);
    }

    println!("\n[TENSOR INFOS]");
    for t in info.tensors.iter().take(15) {
        println!(
            "  {:<28} | dims={:<10?} | type={:<6?} | offset={}",
            t.name, t.dims, t.ggml_type, t.offset
        );
    }
    println!("================================================================");
    Ok(())
}

// 4. Chạy và kiểm chứng trên PowerShell
// cargo run --release

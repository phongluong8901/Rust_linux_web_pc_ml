// Sang Bước 2 của semantic-file-search: tích hợp ort (dùng lại cơ chế load-dynamic + onnxruntime.dll v1.20.1 đã chạy ổn định ở onnx-vision-cam) và bộ tách từ WordPiece thuần Rust để nạp mô hình all-MiniLM-L6-v2 (ONNX quantized ~23 MB), tạo vector embedding 384 chiều cho từng đoạn văn bản và lưu dưới dạng BLOB vào SQLite.

use ort::session::Session; // [M] Phiên chạy mô hình ONNX Runtime cục bộ
use ort::value::Tensor; // [M] Đóng gói tensor input_ids / attention_mask / token_type_ids
use rusqlite::{params, Connection};
use std::collections::HashMap; // [M] Lưu bảng từ điển WordPiece (token -> id)
use std::env;
use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant; // [M] Đo thời gian tạo embedding cho toàn bộ đoạn văn

const CHUNK_MAX_CHARS: usize = 400;
const MAX_SEQ_LEN: usize = 256; // [M] Độ dài chuỗi token tối đa đưa vào all-MiniLM-L6-v2

struct DocChunk {
    source_path: String,
    chunk_index: usize,
    content: String,
}

// [M] Bộ tách từ WordPiece thuần Rust (đọc trực tiếp vocab.txt, không cần biên dịch C/C++)
struct WordPieceTokenizer {
    vocab: HashMap<String, i64>,
    cls_id: i64,
    sep_id: i64,
    unk_id: i64,
}

impl WordPieceTokenizer {
    fn from_vocab_file(path: &str) -> Result<Self, Box<dyn Error>> {
        let content = fs::read_to_string(path)
            .map_err(|e| format!("Khong doc duoc file tu dien '{path}': {e}"))?;
        let mut vocab = HashMap::new();
        for (idx, line) in content.lines().enumerate() {
            vocab.insert(line.trim().to_string(), idx as i64);
        }
        let cls_id = *vocab
            .get("[CLS]")
            .ok_or("Thieu token [CLS] trong vocab.txt")?;
        let sep_id = *vocab
            .get("[SEP]")
            .ok_or("Thieu token [SEP] trong vocab.txt")?;
        let unk_id = *vocab
            .get("[UNK]")
            .ok_or("Thieu token [UNK] trong vocab.txt")?;
        Ok(Self {
            vocab,
            cls_id,
            sep_id,
            unk_id,
        })
    }

    // Tách sơ bộ câu thành các từ/dấu câu chữ thường
    fn basic_tokenize(text: &str) -> Vec<String> {
        let mut words = Vec::new();
        let mut cur = String::new();
        for ch in text.to_lowercase().chars() {
            if ch.is_whitespace() {
                if !cur.is_empty() {
                    words.push(std::mem::take(&mut cur));
                }
            } else if ch.is_ascii_punctuation() {
                if !cur.is_empty() {
                    words.push(std::mem::take(&mut cur));
                }
                words.push(ch.to_string());
            } else {
                cur.push(ch);
            }
        }
        if !cur.is_empty() {
            words.push(cur);
        }
        words
    }

    // Chuyển 1 đoạn văn bản thành (input_ids, attention_mask, token_type_ids)
    fn encode(&self, text: &str, max_len: usize) -> (Vec<i64>, Vec<i64>, Vec<i64>) {
        let mut ids = Vec::with_capacity(max_len);
        ids.push(self.cls_id);

        for word in Self::basic_tokenize(text) {
            if ids.len() >= max_len - 1 {
                break;
            }
            if let Some(&id) = self.vocab.get(&word) {
                ids.push(id);
                continue;
            }

            // Tách subword theo chuẩn WordPiece (thêm tiền tố "##" cho các mảnh phía sau)
            let chars: Vec<char> = word.chars().collect();
            let mut start = 0;
            let mut sub_ids = Vec::new();
            let mut is_unknown = false;

            while start < chars.len() {
                let mut end = chars.len();
                let mut found = None;
                while start < end {
                    let mut substr: String = chars[start..end].iter().collect();
                    if start > 0 {
                        substr = format!("##{substr}");
                    }
                    if let Some(&id) = self.vocab.get(&substr) {
                        found = Some(id);
                        break;
                    }
                    end -= 1;
                }
                match found {
                    Some(id) => {
                        sub_ids.push(id);
                        start = end;
                    }
                    None => {
                        is_unknown = true;
                        break;
                    }
                }
            }

            if is_unknown {
                ids.push(self.unk_id);
            } else {
                for id in sub_ids {
                    if ids.len() >= max_len - 1 {
                        break;
                    }
                    ids.push(id);
                }
            }
        }

        ids.push(self.sep_id);
        let len = ids.len();
        let attention_mask = vec![1_i64; len];
        let token_type_ids = vec![0_i64; len];
        (ids, attention_mask, token_type_ids)
    }
}

// [M] Tự động trỏ ORT_DYLIB_PATH tới onnxruntime.dll cùng thư mục .exe hoặc thư mục dự án
fn setup_onnxruntime_dylib() -> Result<(), Box<dyn Error>> {
    if env::var("ORT_DYLIB_PATH").is_err() {
        let mut dll_path = env::current_exe()?;
        dll_path.pop();
        dll_path.push("onnxruntime.dll");
        if dll_path.exists() {
            unsafe {
                env::set_var("ORT_DYLIB_PATH", dll_path);
            }
        } else if Path::new("onnxruntime.dll").exists() {
            unsafe {
                env::set_var("ORT_DYLIB_PATH", "onnxruntime.dll");
            }
        }
    }
    Ok(())
}

// [M] Chạy suy luận ONNX -> Mean Pooling theo attention_mask -> chuẩn hóa L2 ra vector 384 chiều
fn embed_text(
    session: &Session,
    tokenizer: &WordPieceTokenizer,
    text: &str,
) -> Result<Vec<f32>, Box<dyn Error>> {
    let (input_ids, attention_mask, token_type_ids) = tokenizer.encode(text, MAX_SEQ_LEN);
    let seq_len = input_ids.len();

    let ids_tensor = Tensor::from_array(([1_usize, seq_len], input_ids))?;
    let mask_tensor = Tensor::from_array(([1_usize, seq_len], attention_mask.clone()))?;
    let type_tensor = Tensor::from_array(([1_usize, seq_len], token_type_ids))?;

    let outputs = session.run(ort::inputs![
        "input_ids" => ids_tensor,
        "attention_mask" => mask_tensor,
        "token_type_ids" => type_tensor
    ]?)?;

    // Output có dạng [1, seq_len, hidden_size (384)]
    let (out_shape, out_data) = outputs[0].try_extract_raw_tensor::<f32>()?;
    let hidden_size = out_shape[2] as usize;

    let mut pooled = vec![0.0_f32; hidden_size];
    let mut valid_tokens = 0.0_f32;

    for (t, &mask) in attention_mask.iter().enumerate() {
        if mask == 0 {
            continue;
        }
        let offset = t * hidden_size;
        for d in 0..hidden_size {
            pooled[d] += out_data[offset + d];
        }
        valid_tokens += 1.0;
    }

    if valid_tokens > 0.0 {
        for v in &mut pooled {
            *v /= valid_tokens;
        }
    }

    // Chuẩn hóa L2 để bước tính Cosine Similarity chỉ cần nhân vô hướng (dot product)
    let norm = pooled.iter().map(|v| v * v).sum::<f32>().sqrt();
    if norm > 0.0 {
        for v in &mut pooled {
            *v /= norm;
        }
    }

    Ok(pooled)
}

// [M] Chuyển Vec<f32> thành mảng byte (little-endian) để lưu gọn vào cột BLOB của SQLite
fn f32_slice_to_bytes(vec: &[f32]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(vec.len() * 4);
    for &v in vec {
        bytes.extend_from_slice(&v.to_le_bytes());
    }
    bytes
}

fn collect_text_files(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), Box<dyn Error>> {
    if !dir.exists() {
        return Err(format!("Thu muc khong ton tai: {}", dir.display()).into());
    }

    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if path.is_dir() {
            collect_text_files(&path, out)?;
        } else if path.is_file() {
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .map(|s| s.to_ascii_lowercase());
            if matches!(ext.as_deref(), Some("txt") | Some("md")) {
                out.push(path);
            }
        }
    }
    Ok(())
}

fn chunk_text(source_path: &str, text: &str, max_chars: usize) -> Vec<DocChunk> {
    let normalized = text.replace("\r\n", "\n");
    let mut chunks = Vec::new();
    let mut current = String::new();

    for paragraph in normalized.split("\n\n") {
        let p = paragraph.trim();
        if p.is_empty() {
            continue;
        }

        if !current.is_empty() && current.chars().count() + p.chars().count() + 2 > max_chars {
            chunks.push(DocChunk {
                source_path: source_path.to_string(),
                chunk_index: chunks.len(),
                content: current.trim().to_string(),
            });
            current.clear();
        }

        if p.chars().count() > max_chars {
            let mut slice_buf = String::new();
            for ch in p.chars() {
                slice_buf.push(ch);
                if slice_buf.chars().count() >= max_chars {
                    chunks.push(DocChunk {
                        source_path: source_path.to_string(),
                        chunk_index: chunks.len(),
                        content: slice_buf.trim().to_string(),
                    });
                    slice_buf.clear();
                }
            }
            if !slice_buf.trim().is_empty() {
                current.push_str(slice_buf.trim());
                current.push('\n');
            }
        } else {
            current.push_str(p);
            current.push_str("\n\n");
        }
    }

    if !current.trim().is_empty() {
        chunks.push(DocChunk {
            source_path: source_path.to_string(),
            chunk_index: chunks.len(),
            content: current.trim().to_string(),
        });
    }

    chunks
}

fn init_sqlite_schema(conn: &Connection) -> Result<(), Box<dyn Error>> {
    conn.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS doc_chunks (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            source_path TEXT NOT NULL,
            chunk_index INTEGER NOT NULL,
            content TEXT NOT NULL,
            embedding BLOB,
            UNIQUE(source_path, chunk_index)
        );
        ",
    )?;
    Ok(())
}

fn ensure_sample_docs(docs_dir: &Path) -> Result<(), Box<dyn Error>> {
    if !docs_dir.exists() {
        fs::create_dir_all(docs_dir)?;
    }

    let sample_md = docs_dir.join("rust_ownership.md");
    if !sample_md.exists() {
        fs::write(
            sample_md,
            "# Ownership va Borrowing trong Rust\n\n\
             Moi gia tri trong Rust chi co mot chu so huu (owner) tai mot thoi diem. \
             Khi gan gia tri sang bien khac, quyen so huu duoc chuyen giao (move) de tranh giai phong bo nho hai lan.\n\n\
             Muon doc du lieu ma khong mat quyen so huu, ta dung tham chieu muon (&T) hoac tham chieu ghi (&mut T).",
        )?;
    }

    let sample_txt = docs_dir.join("sqlite_index.txt");
    if !sample_txt.exists() {
        fs::write(
            sample_txt,
            "SQLite luu toan bo co so du lieu trong mot file duy nhat tren dia.\n\n\
             Khi ket hop voi vector embedding, ta co the luu mang float32 duoi dang BLOB va tinh cosine similarity de tim tai lieu theo ngu nghia.",
        )?;
    }

    Ok(())
}

fn main() -> Result<(), Box<dyn Error>> {
    setup_onnxruntime_dylib()?; // [M]

    // Cú pháp: cargo run --release -- [thu_muc_tai_lieu] [file_sqlite.db] [model.onnx] [vocab.txt]
    let docs_arg = env::args().nth(1).unwrap_or_else(|| "docs".to_string());
    let db_path = env::args()
        .nth(2)
        .unwrap_or_else(|| "semantic_search.db".to_string());
    let model_path = env::args()
        .nth(3)
        .unwrap_or_else(|| "model_quantized.onnx".to_string()); // [M]
    let vocab_path = env::args()
        .nth(4)
        .unwrap_or_else(|| "vocab.txt".to_string()); // [M]

    // 1. Quét tài liệu và chia đoạn
    let docs_dir = Path::new(&docs_arg);
    ensure_sample_docs(docs_dir)?;

    let mut files = Vec::new();
    collect_text_files(docs_dir, &mut files)?;

    let mut all_chunks = Vec::new();
    for file_path in &files {
        let content = fs::read_to_string(file_path)?;
        let file_str = file_path.to_string_lossy().to_string();
        all_chunks.extend(chunk_text(&file_str, &content, CHUNK_MAX_CHARS));
    }

    // 2. [M] Nạp bộ tách từ vocab.txt và mô hình embedding ONNX
    let tokenizer = WordPieceTokenizer::from_vocab_file(&vocab_path)?;
    let t_load = Instant::now();
    let session = Session::builder()?
        .commit_from_file(&model_path)
        .map_err(|e| format!("Khong nap duoc model '{model_path}': {e}"))?;
    println!(
        "[MODEL] Da nap '{model_path}' trong {:.1} ms",
        t_load.elapsed().as_secs_f64() * 1000.0
    );

    // 3. [M] Tạo vector embedding cho từng đoạn văn và lưu vào SQLite
    let mut conn = Connection::open(&db_path)?;
    init_sqlite_schema(&conn)?;

    let t_embed = Instant::now();
    let tx = conn.transaction()?;
    let mut embed_dim = 0_usize;

    for chunk in &all_chunks {
        let vector = embed_text(&session, &tokenizer, &chunk.content)?;
        embed_dim = vector.len();
        let blob = f32_slice_to_bytes(&vector);

        tx.execute(
            "INSERT INTO doc_chunks (source_path, chunk_index, content, embedding)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(source_path, chunk_index) DO UPDATE SET
                 content = excluded.content,
                 embedding = excluded.embedding",
            params![
                chunk.source_path,
                chunk.chunk_index as i64,
                chunk.content,
                blob
            ],
        )?;
    }
    tx.commit()?;

    let embedded_rows: i64 = conn.query_row(
        "SELECT COUNT(*) FROM doc_chunks WHERE embedding IS NOT NULL",
        [],
        |row| row.get(0),
    )?;

    println!(
        "[EMBED] Da tao vector {} chieu cho {} doan trong {:.1} ms",
        embed_dim,
        all_chunks.len(),
        t_embed.elapsed().as_secs_f64() * 1000.0
    );
    println!("[SQLITE] Luu thanh cong vao '{db_path}' | So chunk co embedding: {embedded_rows}");

    Ok(())
}

// 3. Tải mô hình all-MiniLM-L6-v2 (quantized), copy onnxruntime.dll và chạy thử
// # 1. Copy sẵn onnxruntime.dll (v1.20.1) từ dự án onnx-vision-cam sang đây
// Copy-Item "..\onnx-vision-cam\onnxruntime.dll" -Destination "onnxruntime.dll" -Force

// # 2. Tải mô hình embedding all-MiniLM-L6-v2 (~23 MB) và từ điển vocab.txt (~232 KB)
// if (-not (Test-Path "model_quantized.onnx")) {
//     curl.exe -L -o model_quantized.onnx "https://huggingface.co/Xenova/all-MiniLM-L6-v2/resolve/main/onnx/model_quantized.onnx"
// }
// if (-not (Test-Path "vocab.txt")) {
//     curl.exe -L -o vocab.txt "https://huggingface.co/Xenova/all-MiniLM-L6-v2/resolve/main/vocab.txt"
// }

// # 3. Chạy lập chỉ mục và tạo vector embedding lưu vào SQLite
// cargo run --release -- docs semantic_search.db
// Kết quả sẽ in [EMBED] Da tao vector 384 chieu cho ... doan và xác nhận toàn bộ chunk đã có vector trong semantic_search.db.

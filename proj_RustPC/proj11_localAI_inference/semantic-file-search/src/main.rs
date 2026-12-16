// Sang Bước 3 (bước cuối của semantic-file-search & Nhóm 11): bổ sung chế độ tìm kiếm ngữ nghĩa (search) — chuyển câu truy vấn tự nhiên thành vector 384 chiều bằng chính all-MiniLM-L6-v2, đọc toàn bộ vector đoạn văn trong SQLite, tính Cosine Similarity (tích vô hướng vì vector đã chuẩn hóa L2) và trả về Top-K đoạn tài liệu liên quan nhất.

use ort::session::Session;
use ort::value::Tensor;
use rusqlite::{params, Connection};
use std::collections::HashMap;
use std::env;
use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

const CHUNK_MAX_CHARS: usize = 400;
const MAX_SEQ_LEN: usize = 256;

struct DocChunk {
    source_path: String,
    chunk_index: usize,
    content: String,
}

// [M] Lưu 1 kết quả tìm kiếm kèm điểm tương đồng Cosine Similarity
struct SearchHit {
    score: f32,
    source_path: String,
    chunk_index: i64,
    content: String,
}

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

    let norm = pooled.iter().map(|v| v * v).sum::<f32>().sqrt();
    if norm > 0.0 {
        for v in &mut pooled {
            *v /= norm;
        }
    }

    Ok(pooled)
}

fn f32_slice_to_bytes(vec: &[f32]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(vec.len() * 4);
    for &v in vec {
        bytes.extend_from_slice(&v.to_le_bytes());
    }
    bytes
}

// [M] Giải mã cột BLOB từ SQLite trở lại thành Vec<f32>
fn bytes_to_f32_vec(bytes: &[u8]) -> Vec<f32> {
    bytes
        .chunks_exact(4)
        .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        .collect()
}

// [M] Tính Cosine Similarity (vì cả 2 vector đã chuẩn hóa L2 nên chỉ cần tích vô hướng)
fn cosine_similarity(a: &[f32], b: &[f32]) -> f32 {
    if a.len() != b.len() {
        return 0.0;
    }
    a.iter().zip(b.iter()).map(|(x, y)| x * y).sum()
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

// [M] Chế độ lập chỉ mục (index): quét file, chia đoạn, tạo vector và lưu SQLite
fn run_index(
    docs_arg: &str,
    db_path: &str,
    model_path: &str,
    vocab_path: &str,
) -> Result<(), Box<dyn Error>> {
    let docs_dir = Path::new(docs_arg);
    ensure_sample_docs(docs_dir)?;

    let mut files = Vec::new();
    collect_text_files(docs_dir, &mut files)?;

    let mut all_chunks = Vec::new();
    for file_path in &files {
        let content = fs::read_to_string(file_path)?;
        let file_str = file_path.to_string_lossy().to_string();
        all_chunks.extend(chunk_text(&file_str, &content, CHUNK_MAX_CHARS));
    }

    let tokenizer = WordPieceTokenizer::from_vocab_file(vocab_path)?;
    let session = Session::builder()?
        .commit_from_file(model_path)
        .map_err(|e| format!("Khong nap duoc model '{model_path}': {e}"))?;

    let mut conn = Connection::open(db_path)?;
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

    println!(
        "[INDEX] Da lap chi muc {} file ({} doan, vector {} chieu) vao '{}' trong {:.1} ms",
        files.len(),
        all_chunks.len(),
        embed_dim,
        db_path,
        t_embed.elapsed().as_secs_f64() * 1000.0
    );
    Ok(())
}

// [M] Chế độ tìm kiếm ngữ nghĩa (search): tạo vector câu hỏi -> chấm điểm toàn bộ chunk trong SQLite
fn run_search(
    query: &str,
    top_k: usize,
    db_path: &str,
    model_path: &str,
    vocab_path: &str,
) -> Result<(), Box<dyn Error>> {
    let t_start = Instant::now();
    let tokenizer = WordPieceTokenizer::from_vocab_file(vocab_path)?;
    let session = Session::builder()?
        .commit_from_file(model_path)
        .map_err(|e| format!("Khong nap duoc model '{model_path}': {e}"))?;

    let query_vec = embed_text(&session, &tokenizer, query)?;

    let conn = Connection::open(db_path)?;
    let mut stmt = conn.prepare(
        "SELECT source_path, chunk_index, content, embedding
         FROM doc_chunks
         WHERE embedding IS NOT NULL",
    )?;

    let mut hits: Vec<SearchHit> = Vec::new();
    let rows = stmt.query_map([], |row| {
        let source_path: String = row.get(0)?;
        let chunk_index: i64 = row.get(1)?;
        let content: String = row.get(2)?;
        let blob: Vec<u8> = row.get(3)?;
        Ok((source_path, chunk_index, content, blob))
    })?;

    for row in rows {
        let (source_path, chunk_index, content, blob) = row?;
        let doc_vec = bytes_to_f32_vec(&blob);
        let score = cosine_similarity(&query_vec, &doc_vec);
        hits.push(SearchHit {
            score,
            source_path,
            chunk_index,
            content,
        });
    }

    // Sắp xếp giảm dần theo điểm tương đồng Cosine
    hits.sort_by(|a, b| b.score.total_cmp(&a.score));

    println!(
        "[SEARCH] Cau hoi: \"{query}\" | Quet {} doan trong {:.1} ms\n",
        hits.len(),
        t_start.elapsed().as_secs_f64() * 1000.0
    );

    for (rank, hit) in hits.iter().take(top_k).enumerate() {
        let preview = hit.content.replace('\n', " ");
        println!(
            "  #{:<2} [Score: {:.4}] {} (chunk #{})",
            rank + 1,
            hit.score,
            hit.source_path,
            hit.chunk_index
        );
        println!("      {}\n", preview);
    }

    Ok(())
}

fn main() -> Result<(), Box<dyn Error>> {
    setup_onnxruntime_dylib()?;

    // [M] Hỗ trợ 2 lệnh con:
    //   1) cargo run --release -- index [docs_dir] [db_path] [model.onnx] [vocab.txt]
    //   2) cargo run --release -- search "<cau_hoi>" [top_k] [db_path] [model.onnx] [vocab.txt]
    let mode = env::args().nth(1).unwrap_or_else(|| "index".to_string());

    match mode.as_str() {
        "index" => {
            let docs_arg = env::args().nth(2).unwrap_or_else(|| "docs".to_string());
            let db_path = env::args()
                .nth(3)
                .unwrap_or_else(|| "semantic_search.db".to_string());
            let model_path = env::args()
                .nth(4)
                .unwrap_or_else(|| "model_quantized.onnx".to_string());
            let vocab_path = env::args()
                .nth(5)
                .unwrap_or_else(|| "vocab.txt".to_string());
            run_index(&docs_arg, &db_path, &model_path, &vocab_path)?;
        }
        "search" => {
            let query = env::args()
                .nth(2)
                .ok_or("Thieu cau truy van! Vi du: cargo run --release -- search \"memory ownership in rust\"")?;
            let top_k: usize = env::args()
                .nth(3)
                .map(|s| s.parse())
                .transpose()?
                .unwrap_or(3);
            let db_path = env::args()
                .nth(4)
                .unwrap_or_else(|| "semantic_search.db".to_string());
            let model_path = env::args()
                .nth(5)
                .unwrap_or_else(|| "model_quantized.onnx".to_string());
            let vocab_path = env::args()
                .nth(6)
                .unwrap_or_else(|| "vocab.txt".to_string());
            run_search(&query, top_k, &db_path, &model_path, &vocab_path)?;
        }
        _ => {
            return Err("Lenh khong hop le. Dung `index` hoac `search`.".into());
        }
    }

    Ok(())
}

// 2. Chạy và kiểm tra tìm kiếm ngữ nghĩa
// # 1. Lập chỉ mục thư mục docs (nếu có thêm file .txt/.md mới vào docs, chỉ cần chạy lại lệnh này)
// cargo run --release -- index docs semantic_search.db

// # 2. Tìm kiếm theo ngữ nghĩa (không cần gõ đúng từ khóa trong file)
// cargo run --release -- search "quyen so huu bo nho va tham chieu" 3
// cargo run --release -- search "luu vector trong co so du lieu mot file" 3
// Kết quả sẽ xếp hạng đoạn trích từ rust_ownership.md lên top #1 cho câu hỏi đầu và sqlite_index.txt lên top #1 cho câu hỏi thứ hai kèm điểm Cosine Similarity.

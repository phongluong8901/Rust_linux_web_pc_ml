use rusqlite::{params, Connection}; // Kết nối SQLite và truyền tham số truy vấn an toàn (chống SQL injection)
use std::env; // Đọc đường dẫn thư mục tài liệu và file SQLite từ dòng lệnh
use std::error::Error; // Kiểu lỗi tổng quát cho hàm main
use std::fs; // Duyệt thư mục và đọc nội dung file văn bản (.txt, .md)
use std::path::{Path, PathBuf}; // Thao tác đường dẫn file đa nền tảng

const CHUNK_MAX_CHARS: usize = 400; // Độ dài tối đa mỗi đoạn văn bản (ký tự) để giữ đủ ngữ cảnh

// Đại diện cho một đoạn văn bản trích xuất từ file tài liệu
struct DocChunk {
    source_path: String, // Đường dẫn file nguồn (.txt / .md)
    chunk_index: usize,  // Số thứ tự đoạn trong file đó
    content: String,     // Nội dung văn bản của đoạn
}

// Đệ quy quét thư mục và thu thập toàn bộ file có phần mở rộng .txt hoặc .md
fn collect_text_files(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), Box<dyn Error>> {
    if !dir.exists() {
        return Err(format!("Thu muc khong ton tai: {}", dir.display()).into());
    }

    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if path.is_dir() {
            collect_text_files(&path, out)?; // Đi sâu vào thư mục con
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

// Chia nội dung 1 file thành các đoạn văn bản ngắn theo ranh giới dòng/khoảng trắng
fn chunk_text(source_path: &str, text: &str, max_chars: usize) -> Vec<DocChunk> {
    let normalized = text.replace("\r\n", "\n");
    let mut chunks = Vec::new();
    let mut current = String::new();

    for paragraph in normalized.split("\n\n") {
        let p = paragraph.trim();
        if p.is_empty() {
            continue;
        }

        // Nếu đoạn hiện tại cộng thêm đoạn mới vượt ngưỡng, chốt lưu 1 chunk
        if !current.is_empty() && current.chars().count() + p.chars().count() + 2 > max_chars {
            chunks.push(DocChunk {
                source_path: source_path.to_string(),
                chunk_index: chunks.len(),
                content: current.trim().to_string(),
            });
            current.clear();
        }

        // Nếu riêng 1 đoạn quá dài so với max_chars, cắt nhỏ theo từng cửa sổ ký tự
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

// Khởi tạo bảng lưu đoạn văn bản và vector embedding (dạng BLOB byte) trong SQLite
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

// Tạo vài file ghi chú mẫu nếu thư mục tài liệu chưa có để kiểm tra ngay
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
    // Cú pháp: cargo run -- [thu_muc_tai_lieu] [file_sqlite.db]
    let docs_arg = env::args().nth(1).unwrap_or_else(|| "docs".to_string());
    let db_path = env::args()
        .nth(2)
        .unwrap_or_else(|| "semantic_search.db".to_string());

    let docs_dir = Path::new(&docs_arg);
    ensure_sample_docs(docs_dir)?;

    let mut files = Vec::new();
    collect_text_files(docs_dir, &mut files)?;

    let mut all_chunks = Vec::new();
    for file_path in &files {
        let content = fs::read_to_string(file_path)?;
        let file_str = file_path.to_string_lossy().to_string();
        let mut file_chunks = chunk_text(&file_str, &content, CHUNK_MAX_CHARS);
        all_chunks.append(&mut file_chunks);
    }

    let mut conn = Connection::open(&db_path)?;
    init_sqlite_schema(&conn)?;

    let tx = conn.transaction()?; // Gom toàn bộ thao tác ghi vào 1 transaction để tăng tốc độ ghi SQLite
    for chunk in &all_chunks {
        tx.execute(
            "INSERT INTO doc_chunks (source_path, chunk_index, content, embedding)
             VALUES (?1, ?2, ?3, NULL)
             ON CONFLICT(source_path, chunk_index) DO UPDATE SET
                 content = excluded.content,
                 embedding = NULL",
            params![chunk.source_path, chunk.chunk_index as i64, chunk.content],
        )?;
    }
    tx.commit()?;

    let total_rows: i64 =
        conn.query_row("SELECT COUNT(*) FROM doc_chunks", [], |row| row.get(0))?;

    println!(
        "[SCAN] Thu muc tai lieu : {docs_arg} ({} file .txt/.md)",
        files.len()
    );
    println!(
        "[CHUNK] Tao duoc {} doan van ban (max {CHUNK_MAX_CHARS} ky tu/doan)",
        all_chunks.len()
    );
    println!("[SQLITE] Da luu vao '{db_path}' | Tong so chunk trong DB: {total_rows}");

    Ok(())
}

// 4. Chạy và kiểm tra
// cargo run -- docs semantic_search.db
// Chương trình sẽ tạo thư mục docs với 2 file mẫu (rust_ownership.md và sqlite_index.txt), chia thành các đoạn văn bản và lưu vào bảng doc_chunks trong file semantic_search.db.

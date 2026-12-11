// 4. Tạo file src/lib.rs
// Hàm chunk_documents nhận danh sách văn bản từ Python, nhả GIL, chạy song song bằng rayon để:

// Gom khoảng trắng thừa (split_whitespace).

// Cắt theo cửa sổ trượt chunk_words từ, có gối đầu overlap từ (giữ ngữ cảnh cho RAG).

// Nhập các kiểu và macro cốt lõi của PyO3 (#[pyfunction], #[pymodule], Python, PyResult, PyModule...)
use pyo3::prelude::*;
// Nhập các trait của Rayon để dùng `.par_iter()` (chạy vòng lặp song song trên nhiều nhân CPU)
use rayon::prelude::*;

// Hàm thuần Rust (không gắn #[pyfunction]): cắt 1 đoạn văn bản thành nhiều chunk có gối đầu (overlap)
fn chunk_single_doc(text: &str, chunk_words: usize, overlap: usize) -> Vec<String> {
    // Nếu kích thước chunk = 0 thì trả về mảng rỗng để tránh vòng lặp vô hạn
    if chunk_words == 0 {
        return Vec::new();
    }
    // Tách chuỗi theo khoảng trắng (tự bỏ khoảng trắng thừa, tab, xuống dòng) thành mảng các lát cắt `&str` (không copy bộ nhớ)
    let words: Vec<&str> = text.split_whitespace().collect();
    // Nếu văn bản không có từ nào thì trả về mảng rỗng
    if words.is_empty() {
        return Vec::new();
    }

    // Tính bước nhảy mỗi lần trượt cửa sổ: `chunk_words - overlap`.
    // `saturating_sub` tránh lỗi tràn số âm (underflow) nếu `overlap >= chunk_words`, `.max(1)` đảm bảo bước nhảy tối thiểu là 1
    let step = chunk_words.saturating_sub(overlap).max(1);
    // Mảng chứa các đoạn văn bản sau khi cắt
    let mut chunks = Vec::new();
    // Con trỏ vị trí bắt đầu của cửa sổ hiện tại
    let mut start = 0usize;

    // Lặp cho đến khi con trỏ vượt quá tổng số từ
    while start < words.len() {
        // Vị trí kết thúc của cửa sổ, không vượt quá tổng số từ
        let end = (start + chunk_words).min(words.len());
        // Ghép các từ từ `start` đến `end` bằng dấu cách và đẩy vào `chunks`
        chunks.push(words[start..end].join(" "));
        // Nếu đã chạm tới từ cuối cùng của văn bản thì dừng luôn (tránh tạo chunk dư bị lặp)
        if end == words.len() {
            break;
        }
        // Dịch cửa sổ sang phải một đoạn `step`
        start += step;
    }
    // Trả về danh sách các chunk của 1 tài liệu
    chunks
}

// Macro của PyO3: biến hàm Rust này thành một hàm Python có thể gọi qua `fast_vec.chunk_documents(...)`
#[pyfunction]
fn chunk_documents(
    // Token đại diện cho việc đang giữ GIL của Python; PyO3 tự động truyền vào, bên Python không cần truyền tham số này
    py: Python<'_>,
    // PyO3 tự động chuyển `list[str]` từ Python sang `Vec<String>` của Rust
    docs: Vec<String>,
    // Số từ tối đa trong mỗi chunk
    chunk_words: usize,
    // Số từ gối đầu giữa 2 chunk liên tiếp
    overlap: usize,
) -> Vec<Vec<String>> {
    // `py.allow_threads(...)`: Tạm thời giải phóng GIL (Global Interpreter Lock) của Python.
    // Nhờ đó các luồng CPU bên trong Rayon có thể chạy song song thật sự mà không bị Python khóa lại.
    py.allow_threads(|| {
        // `.par_iter()`: Rayon tự động chia mảng `docs` cho toàn bộ các nhân CPU xử lý song song
        docs.par_iter()
            // Mỗi luồng xử lý cắt chunk cho từng tài liệu độc lập
            .map(|doc| chunk_single_doc(doc, chunk_words, overlap))
            // Gom kết quả từ các luồng về đúng thứ tự ban đầu thành `Vec<Vec<String>>`
            .collect()
    })
    // Khi thoát khỏi hàm, PyO3 tự động khóa lại GIL và chuyển `Vec<Vec<String>>` thành `list[list[str]]` cho Python
}

// Macro khai báo điểm vào (entry point) của module Python.
// Tên hàm `fast_vec` PHẢI khớp với `[lib] name = "fast_vec"` trong `Cargo.toml`.
#[pymodule]
fn fast_vec(m: &Bound<'_, PyModule>) -> PyResult<()> {
    // Đăng ký hàm `chunk_documents` vào module `fast_vec` để Python gọi được
    m.add_function(wrap_pyfunction!(chunk_documents, m)?)?;
    // Trả về `Ok(())` báo khởi tạo module thành công
    Ok(())
}

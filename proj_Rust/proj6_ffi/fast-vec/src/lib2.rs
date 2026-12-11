// // Kết quả 3.6x là hợp lý cho tác vụ cắt chuỗi: str.split() và join() của Python vốn đã viết bằng C bên dưới, còn phần lớn thời gian của Rust (23.72 ms) nằm ở chi phí copy 12,000 chuỗi String qua lại biên giới FFI.

// // Sang Bước 2 của fast-vec: Top-K Cosine Similarity Search — nơi phép tính số học f32 trên hàng chục nghìn vector sẽ cho thấy độ chênh lệch tốc độ rõ rệt hơn nhiều.

// 1. Cập nhật src/lib.rs
// Thêm hàm cosine_topk (tính Cosine Similarity giữa 1 vector truy vấn query với mảng corpus gồm hàng chục nghìn vector song song bằng rayon, sau đó trả về Top-K cặp (index, score) cao nhất)

use pyo3::prelude::*;
use rayon::prelude::*;

fn chunk_single_doc(text: &str, chunk_words: usize, overlap: usize) -> Vec<String> {
    if chunk_words == 0 {
        return Vec::new();
    }
    let words: Vec<&str> = text.split_whitespace().collect();
    if words.is_empty() {
        return Vec::new();
    }

    let step = chunk_words.saturating_sub(overlap).max(1);
    let mut chunks = Vec::new();
    let mut start = 0usize;

    while start < words.len() {
        let end = (start + chunk_words).min(words.len());
        chunks.push(words[start..end].join(" "));
        if end == words.len() {
            break;
        }
        start += step;
    }
    chunks
}

#[pyfunction]
fn chunk_documents(
    py: Python<'_>,
    docs: Vec<String>,
    chunk_words: usize,
    overlap: usize,
) -> Vec<Vec<String>> {
    py.allow_threads(|| {
        docs.par_iter()
            .map(|doc| chunk_single_doc(doc, chunk_words, overlap))
            .collect()
    })
}

// =========================================================================
// [MỚI] BƯỚC 2: TOP-K COSINE SIMILARITY SEARCH (RAYON + AUTO-VECTORIZATION)
// =========================================================================
#[inline]
fn cosine_sim(a: &[f32], b: &[f32], norm_a: f32) -> f32 {
    let mut dot = 0.0f32;
    let mut norm_b_sq = 0.0f32;
    for (&x, &y) in a.iter().zip(b.iter()) {
        dot += x * y;
        norm_b_sq += y * y;
    }
    let denom = norm_a * norm_b_sq.sqrt();
    if denom == 0.0 {
        0.0
    } else {
        dot / denom
    }
}

/// Tìm Top-K vector giống `query` nhất trong `corpus` (mảng phẳng `num_vecs * dim`).
/// Trả về danh sách `(index, score)` sắp xếp giảm dần theo `score`.
#[pyfunction]
fn cosine_topk(
    py: Python<'_>,
    query: Vec<f32>,
    corpus_flat: Vec<f32>,
    dim: usize,
    top_k: usize,
) -> Vec<(usize, f32)> {
    if dim == 0 || query.len() != dim || corpus_flat.len() < dim || top_k == 0 {
        return Vec::new();
    }

    py.allow_threads(|| {
        let norm_q: f32 = query.iter().map(|&x| x * x).sum::<f32>().sqrt();
        if norm_q == 0.0 {
            return Vec::new();
        }

        // Tính điểm tương đồng song song trên từng lát cắt `dim` phần tử
        let mut scores: Vec<(usize, f32)> = corpus_flat
            .par_chunks_exact(dim)
            .enumerate()
            .map(|(idx, vec)| (idx, cosine_sim(&query, vec, norm_q)))
            .collect();

        // Chỉ sắp xếp một phần (O(N)) để lấy đúng Top-K thay vì sort toàn bộ mảng
        let k = top_k.min(scores.len());
        scores.select_nth_unstable_by(k - 1, |a, b| b.1.total_cmp(&a.1));
        scores.truncate(k);
        scores.sort_unstable_by(|a, b| b.1.total_cmp(&a.1));
        scores
    })
}

#[pymodule]
fn fast_vec(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(chunk_documents, m)?)?;
    m.add_function(wrap_pyfunction!(cosine_topk, m)?)?;
    Ok(())
}

// 3. Build .pyd và chạy thử
// PowerShell

// maturin develop --release
// python bench_cosine.py
// Chạy xong báo mình kết quả để sang Bước 3 (Bước cuối của fast-vec): #[pyclass] VectorIndex — giữ toàn bộ vector đã chuẩn hóa L2 nằm sẵn trong RAM của Rust để mỗi lần tìm kiếm không tốn thời gian copy corpus_flat qua FFI nữa!

// Trong 33.55 ms của Rust ở Bước 2, hơn 30 ms thực chất bị tốn cho việc copy và ép kiểu 3.84 triệu số float từ Python list sang Vec<f32> qua biên giới FFI ở mỗi lần gọi hàm.

// Sang Bước 3 (Bước cuối của fast-vec): #[pyclass] VectorIndex — lưu toàn bộ vector trực tiếp trong RAM của Rust và chuẩn hóa L2 sẵn ngay lúc nạp. Khi đó:

// Mỗi lần tìm kiếm chỉ cần truyền đúng 384 số của query qua FFI (không copy lại corpus).

// Phép Cosine Similarity rút gọn thành tích vô hướng thuần (dot product) vì cả 2 vector đều đã có độ dài bằng 1.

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

        let mut scores: Vec<(usize, f32)> = corpus_flat
            .par_chunks_exact(dim)
            .enumerate()
            .map(|(idx, vec)| (idx, cosine_sim(&query, vec, norm_q)))
            .collect();

        let k = top_k.min(scores.len());
        scores.select_nth_unstable_by(k - 1, |a, b| b.1.total_cmp(&a.1));
        scores.truncate(k);
        scores.sort_unstable_by(|a, b| b.1.total_cmp(&a.1));
        scores
    })
}

// =========================================================================
// [MỚI] BƯỚC 3: #[pyclass] VectorIndex — LƯU TRỰC TIẾP TRONG RAM RUST
// =========================================================================
#[inline]
fn dot_product(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b.iter()).map(|(&x, &y)| x * y).sum()
}

#[inline]
fn normalize_in_place(v: &mut [f32]) {
    let norm = v.iter().map(|&x| x * x).sum::<f32>().sqrt();
    if norm > 0.0 {
        let inv = 1.0 / norm;
        for x in v.iter_mut() {
            *x *= inv;
        }
    }
}

#[pyclass]
struct VectorIndex {
    dim: usize,
    // Lưu phẳng toàn bộ vector đã chuẩn hóa L2 trong 1 vùng nhớ liên tục (cache-friendly)
    data: Vec<f32>,
}

#[pymethods]
impl VectorIndex {
    #[new]
    fn new(dim: usize) -> Self {
        Self {
            dim,
            data: Vec::new(),
        }
    }

    /// Nạp hàng loạt vector phẳng vào RAM Rust và chuẩn hóa L2 song song
    fn add_batch(&mut self, py: Python<'_>, mut vectors_flat: Vec<f32>) {
        if self.dim == 0 || vectors_flat.len() < self.dim {
            return;
        }
        let dim = self.dim;
        py.allow_threads(|| {
            vectors_flat
                .par_chunks_exact_mut(dim)
                .for_each(normalize_in_place);
        });
        let valid_len = (vectors_flat.len() / dim) * dim;
        self.data.extend_from_slice(&vectors_flat[..valid_len]);
    }

    fn len(&self) -> usize {
        if self.dim == 0 {
            0
        } else {
            self.data.len() / self.dim
        }
    }

    /// Tìm Top-K bằng tích vô hướng thuần (không tốn phí copy corpus qua FFI)
    fn search(&self, py: Python<'_>, mut query: Vec<f32>, top_k: usize) -> Vec<(usize, f32)> {
        if self.dim == 0 || query.len() != self.dim || self.data.is_empty() || top_k == 0 {
            return Vec::new();
        }
        let dim = self.dim;
        let data = &self.data;

        py.allow_threads(|| {
            normalize_in_place(&mut query);

            let mut scores: Vec<(usize, f32)> = data
                .par_chunks_exact(dim)
                .enumerate()
                .map(|(idx, vec)| (idx, dot_product(&query, vec)))
                .collect();

            let k = top_k.min(scores.len());
            scores.select_nth_unstable_by(k - 1, |a, b| b.1.total_cmp(&a.1));
            scores.truncate(k);
            scores.sort_unstable_by(|a, b| b.1.total_cmp(&a.1));
            scores
        })
    }
}

#[pymodule]
fn fast_vec(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(chunk_documents, m)?)?;
    m.add_function(wrap_pyfunction!(cosine_topk, m)?)?;
    m.add_class::<VectorIndex>()?;
    Ok(())
}

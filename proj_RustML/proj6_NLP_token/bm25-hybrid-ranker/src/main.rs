// Kết quả Bước 1 quá ấn tượng: 0.006 ms cho 1 truy vấn và 530,926 queries/giây khi chạy song song bằng rayon.

// Sang Bước 2 (bước cuối của bm25-hybrid-ranker & khép lại Nhóm 6 — NLP & Tokenizers): ghép BM25 (Sparse / Keyword Search) với Dense Vector Search (Cosine Similarity) bằng thuật toán Reciprocal Rank Fusion (RRF) thành hệ thống Hybrid Search Ranker hoàn chỉnh.

// Trước khi đọc code, bạn chỉ cần nắm 2 ý cốt lõi của RRF:

// Vì sao không cộng thẳng điểm BM25 + Cosine? Vì thang đo khác hẳn nhau (BM25 có thể là 37.48, còn Cosine luôn nằm trong [-1, 1]).
// Công thức RRF (chỉ dựa trên thứ hạng rank, miễn nhiễm với thang đo):
// $$\text{RRF}(d) = \frac{1}{k + \text{rank}_{\text{BM25}}(d)} + \frac{1}{k + \text{rank}_{\text{Vector}}(d)}$$
// (Với hằng số làm mượt chuẩn $k = 60$; tài liệu nào đứng top ở cả 2 bảng xếp hạng sẽ bật lên hạng #1).

use rayon::prelude::*;
use std::collections::HashMap;
use std::time::Instant;

fn tokenize(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_lowercase())
        .collect()
}

// =========================================================================
// PHẦN 1: BM25 INVERTED INDEX (GIỮ NGUYÊN TỪ BƯỚC 1)
// =========================================================================
pub struct Bm25Index {
    pub doc_count: usize,
    pub avg_doc_len: f32,
    pub doc_lens: Vec<usize>,
    pub postings: HashMap<String, Vec<(usize, u32)>>,
    pub idf: HashMap<String, f32>,
    pub k1: f32,
    pub b: f32,
}

impl Bm25Index {
    pub fn build(docs: &[String], k1: f32, b: f32) -> Self {
        let doc_count = docs.len();
        let mut doc_lens = Vec::with_capacity(doc_count);
        let mut postings: HashMap<String, Vec<(usize, u32)>> = HashMap::new();
        let mut total_len = 0usize;

        for (doc_id, doc) in docs.iter().enumerate() {
            let tokens = tokenize(doc);
            let len = tokens.len();
            doc_lens.push(len);
            total_len += len;

            let mut tf_map: HashMap<String, u32> = HashMap::new();
            for t in tokens {
                *tf_map.entry(t).or_insert(0) += 1;
            }
            for (term, tf) in tf_map {
                postings.entry(term).or_default().push((doc_id, tf));
            }
        }

        let avg_doc_len = if doc_count > 0 {
            total_len as f32 / doc_count as f32
        } else {
            1.0
        };

        let n = doc_count as f32;
        let mut idf = HashMap::with_capacity(postings.len());
        for (term, list) in &postings {
            let df = list.len() as f32;
            let score = ((n - df + 0.5) / (df + 0.5) + 1.0).ln();
            idf.insert(term.clone(), score);
        }

        Self {
            doc_count,
            avg_doc_len,
            doc_lens,
            postings,
            idf,
            k1,
            b,
        }
    }

    pub fn search(&self, query: &str, top_k: usize) -> Vec<(usize, f32)> {
        let q_tokens = tokenize(query);
        let mut doc_scores: HashMap<usize, f32> = HashMap::new();

        for term in q_tokens {
            let Some(post_list) = self.postings.get(&term) else {
                continue;
            };
            let idf_val = self.idf[&term];
            for &(doc_id, tf) in post_list {
                let tf_f = tf as f32;
                let dl = self.doc_lens[doc_id] as f32;
                let norm = 1.0 - self.b + self.b * (dl / self.avg_doc_len);
                let bm25_part = idf_val * (tf_f * (self.k1 + 1.0)) / (tf_f + self.k1 * norm);
                *doc_scores.entry(doc_id).or_insert(0.0) += bm25_part;
            }
        }

        let mut results: Vec<(usize, f32)> = doc_scores.into_iter().collect();
        results.sort_unstable_by(|a, b| b.1.total_cmp(&a.1));
        results.truncate(top_k);
        results
    }
}

// =========================================================================
// PHẦN 2: [M] DENSE VECTOR SEARCH (COSINE SIMILARITY SONG SONG BẰNG RAYON)
// Không gian 4 chiều ngữ nghĩa đại diện cho 4 chủ đề:
//   [0]: Systems/Rust Performance
//   [1]: Data Engineering / RAM
//   [2]: Computer Vision / Tracking
//   [3]: Embedded IoT / Robotics
// =========================================================================
fn cosine_similarity(a: &[f32], b: &[f32]) -> f32 {
    let mut dot = 0.0f32;
    let mut na = 0.0f32;
    let mut nb = 0.0f32;
    for (&x, &y) in a.iter().zip(b.iter()) {
        dot += x * y;
        na += x * x;
        nb += y * y;
    }
    let denom = (na * nb).sqrt();
    if denom > 1e-8 {
        dot / denom
    } else {
        0.0
    }
}

fn vector_search(
    doc_embeddings: &[Vec<f32>],
    query_emb: &[f32],
    top_k: usize,
) -> Vec<(usize, f32)> {
    let mut scores: Vec<(usize, f32)> = doc_embeddings
        .par_iter()
        .enumerate()
        .map(|(doc_id, emb)| (doc_id, cosine_similarity(emb, query_emb)))
        .collect();

    scores.sort_unstable_by(|a, b| b.1.total_cmp(&a.1));
    scores.truncate(top_k);
    scores
}

// =========================================================================
// PHẦN 3: [M] RECIPROCAL RANK FUSION (RRF) - KẾT HỢP BM25 + VECTOR SEARCH
// Công thức: RRF_score(doc) = sum( 1.0 / (k + rank) ) với rank tính từ 1
// =========================================================================
fn rrf_fusion(
    bm25_hits: &[(usize, f32)],
    vec_hits: &[(usize, f32)],
    k: f32,
    top_k: usize,
) -> Vec<(usize, f32)> {
    let mut fused: HashMap<usize, f32> = HashMap::new();

    for (rank0, &(doc_id, _)) in bm25_hits.iter().enumerate() {
        let rank = (rank0 + 1) as f32;
        *fused.entry(doc_id).or_insert(0.0) += 1.0 / (k + rank);
    }

    for (rank0, &(doc_id, _)) in vec_hits.iter().enumerate() {
        let rank = (rank0 + 1) as f32;
        *fused.entry(doc_id).or_insert(0.0) += 1.0 / (k + rank);
    }

    let mut results: Vec<(usize, f32)> = fused.into_iter().collect();
    results.sort_unstable_by(|a, b| b.1.total_cmp(&a.1));
    results.truncate(top_k);
    results
}

fn main() {
    let docs = vec![
        "Rust systems programming with zero-copy tensors and SIMD matrix multiplication."
            .to_string(),
        "Python pandas dataframe processing can use high RAM on large CSV files.".to_string(),
        "ByteTrack uses Kalman Filter and two-stage IoU matching for object tracking.".to_string(),
        "Rust BM25 inverted index and rayon parallel search for ultra fast RAG retrieval."
            .to_string(),
        "ESP32-S3 camera streaming over HTTP with STM32 motor control for IoT robotics."
            .to_string(),
    ];

    // Embedding 4 chiều mô phỏng cho từng tài liệu: [Rust/Perf, Data/RAM, Vision, IoT]
    let doc_embeddings = vec![
        vec![0.95, 0.25, 0.05, 0.00], // doc 0: Rust SIMD
        vec![0.10, 0.95, 0.00, 0.00], // doc 1: Python Pandas RAM
        vec![0.10, 0.00, 0.98, 0.15], // doc 2: ByteTrack Vision
        vec![0.90, 0.30, 0.05, 0.00], // doc 3: Rust BM25 RAG
        vec![0.10, 0.00, 0.25, 0.96], // doc 4: ESP32 STM32 IoT
    ];

    println!("================ BM25-HYBRID-RANKER (STEP 2: RRF) ================");
    let bm25 = Bm25Index::build(&docs, 1.5, 0.75);

    // Câu truy vấn kết hợp:
    //   - Có từ khóa "rust" (BM25 bắt cực mạnh doc 0 & doc 3)
    //   - Ngữ nghĩa nhấn mạnh "fast parallel retrieval & low-level performance"
    let query = "rust parallel retrieval";
    let query_emb = vec![0.92, 0.20, 0.05, 0.00];

    let t0 = Instant::now();
    let bm25_hits = bm25.search(query, 5);
    let vec_hits = vector_search(&doc_embeddings, &query_emb, 5);
    let hybrid_hits = rrf_fusion(&bm25_hits, &vec_hits, 60.0, 3);
    let elapsed_us = t0.elapsed().as_micros();

    println!("Query: \"{query}\" (Hybrid total: {elapsed_us} us)");

    println!("\n[1] CHI BM25 (Keyword Search):");
    for (i, (id, score)) in bm25_hits.iter().take(3).enumerate() {
        println!("  #{} doc={id} | BM25={score:.4} | {}", i + 1, docs[*id]);
    }

    println!("\n[2] CHI VECTOR (Semantic Cosine Search):");
    for (i, (id, score)) in vec_hits.iter().take(3).enumerate() {
        println!("  #{} doc={id} | Cos={score:.4}  | {}", i + 1, docs[*id]);
    }

    println!("\n[3] HYBRID SEARCH (RRF k=60):");
    for (i, (id, score)) in hybrid_hits.iter().enumerate() {
        println!("  #{} doc={id} | RRF={score:.5} | {}", i + 1, docs[*id]);
    }

    println!("==================================================================");
}

// 3. Chạy và kiểm chứng trên PowerShell
// cargo run --release

use rayon::prelude::*;
use std::collections::HashMap;
use std::time::Instant;

// =========================================================================
// PHẦN 1: BỘ TÁCH TỪ ĐƠN GIẢN (TOKENIZER CHO BM25)
// Chuyển chữ thường, loại bỏ dấu câu cơ bản
// =========================================================================
fn tokenize(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_lowercase())
        .collect()
}

// =========================================================================
// PHẦN 2: CẤU TRÚC CHỈ MỤC ĐẢO (INVERTED INDEX) & CHẤM ĐIỂM OKAPI BM25
// =========================================================================
pub struct Bm25Index {
    pub doc_count: usize,
    pub avg_doc_len: f32,
    pub doc_lens: Vec<usize>,
    // Inverted Index: term -> danh sách (doc_id, term_frequency_in_doc)
    pub postings: HashMap<String, Vec<(usize, u32)>>,
    // Lưu sẵn IDF của từng term để khi truy vấn chỉ cần tra O(1)
    pub idf: HashMap<String, f32>,
    // Tham số chuẩn của Okapi BM25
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

            // Đếm tần suất từng từ trong tài liệu hiện tại
            let mut tf_map: HashMap<String, u32> = HashMap::new();
            for t in tokens {
                *tf_map.entry(t).or_insert(0) += 1;
            }

            // Đưa vào Inverted Index
            for (term, tf) in tf_map {
                postings.entry(term).or_default().push((doc_id, tf));
            }
        }

        let avg_doc_len = if doc_count > 0 {
            total_len as f32 / doc_count as f32
        } else {
            1.0
        };

        // Tính trước IDF (công thức Lucene / Okapi BM25 chuẩn, luôn >= 0):
        // IDF(t) = ln(1 + (N - df + 0.5) / (df + 0.5))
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

    // Chấm điểm 1 truy vấn bằng cách duyệt Inverted Index (O(tổng độ dài posting list))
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

    // Tìm kiếm hàng loạt (Batch Search) song song đa luồng bằng Rayon
    pub fn search_batch_par(&self, queries: &[&str], top_k: usize) -> Vec<Vec<(usize, f32)>> {
        queries.par_iter().map(|q| self.search(q, top_k)).collect()
    }
}

fn main() {
    // 1. Tạo tập 5 tài liệu cốt lõi để kiểm chứng thứ hạng BM25
    let mut docs = vec![
        "Rust systems programming with zero-copy tensors and SIMD matrix multiplication."
            .to_string(),
        "Python pandas dataframe processing can use high RAM on large CSV files.".to_string(),
        "ByteTrack uses Kalman Filter and two-stage IoU matching for object tracking.".to_string(),
        "Rust BM25 inverted index and rayon parallel search for ultra fast RAG retrieval."
            .to_string(),
        "ESP32-S3 camera streaming over HTTP with STM32 motor control for IoT robotics."
            .to_string(),
    ];

    // 2. Nhân bản thêm ~20.000 tài liệu nền để benchmark hiệu năng thực tế
    for i in 0..20_000 {
        docs.push(format!(
            "Document #{i}: General software engineering notes about databases, web APIs, and cloud servers."
        ));
    }

    println!("================ BM25-HYBRID-RANKER (STEP 1) ================");
    let t_build = Instant::now();
    let index = Bm25Index::build(&docs, 1.5, 0.75);
    println!(
        "[INDEX] Xay dung Inverted Index cho {} docs ({} unique terms) trong {:.2} ms",
        index.doc_count,
        index.postings.len(),
        t_build.elapsed().as_secs_f64() * 1000.0
    );

    // 3. Kiểm chứng tìm kiếm đơn
    let query = "rust fast rag search";
    let t_q = Instant::now();
    let hits = index.search(query, 3);
    println!(
        "\nQuery: \"{}\" ({:.3} ms)",
        query,
        t_q.elapsed().as_secs_f64() * 1000.0
    );
    for (rank, (doc_id, score)) in hits.iter().enumerate() {
        println!(
            "  #{} [doc_id={:<5} | BM25={:.4}] {}",
            rank + 1,
            doc_id,
            score,
            docs[*doc_id]
        );
    }

    // 4. Benchmark Batch Search song song bằng Rayon (200 truy vấn trên 20.005 tài liệu)
    let queries: Vec<&str> = [
        "rust zero-copy simd",
        "kalman filter tracking",
        "esp32 camera robotics",
        "python pandas ram",
    ]
    .iter()
    .copied()
    .cycle()
    .take(200)
    .collect();

    let t_par = Instant::now();
    let _batch_res = index.search_batch_par(&queries, 5);
    let par_ms = t_par.elapsed().as_secs_f64() * 1000.0;
    println!("-------------------------------------------------------------");
    println!(
        "[RAYON BENCH] 200 queries x 20,005 docs -> {:.2} ms ({:.0} queries/giay)",
        par_ms,
        200.0 / (par_ms / 1000.0)
    );
    println!("=============================================================");
}

// 4. Chạy và kiểm chứng trên PowerShell
// cargo run --release

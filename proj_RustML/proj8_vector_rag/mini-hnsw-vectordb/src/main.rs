use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashSet};
use std::time::Instant;

// =========================================================================
// PHẦN 1: KHOẢNG CÁCH COSINE & PHẦN TỬ HEAP (MIN-HEAP / MAX-HEAP)
// =========================================================================
#[inline]
fn cosine_distance(a: &[f32], b: &[f32]) -> f32 {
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
        1.0 - (dot / denom) // 0.0 = giống hệt, 2.0 = ngược chiều
    } else {
        1.0
    }
}

// Max-Heap mặc định: pop() trả về phần tử có khoảng cách LỚN NHẤT (dùng cho `results`)
#[derive(Clone, Copy)]
struct MaxDist {
    id: usize,
    dist: f32,
}
impl PartialEq for MaxDist {
    fn eq(&self, other: &Self) -> bool {
        self.dist.to_bits() == other.dist.to_bits()
    }
}
impl Eq for MaxDist {}
impl PartialOrd for MaxDist {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for MaxDist {
    fn cmp(&self, other: &Self) -> Ordering {
        self.dist.total_cmp(&other.dist)
    }
}

// Min-Heap: pop() trả về phần tử có khoảng cách NHỎ NHẤT (dùng cho `candidates`)
#[derive(Clone, Copy)]
struct MinDist {
    id: usize,
    dist: f32,
}
impl PartialEq for MinDist {
    fn eq(&self, other: &Self) -> bool {
        self.dist.to_bits() == other.dist.to_bits()
    }
}
impl Eq for MinDist {}
impl PartialOrd for MinDist {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for MinDist {
    fn cmp(&self, other: &Self) -> Ordering {
        other.dist.total_cmp(&self.dist)
    }
}

// =========================================================================
// PHẦN 2: CẤU TRÚC ĐỒ THỊ HNSW (HIERARCHICAL NAVIGABLE SMALL WORLD)
// =========================================================================
#[derive(Serialize, Deserialize)]
pub struct HnswIndex {
    pub m: usize,               // Số láng giềng tối đa ở tầng >= 1 (vd: 16)
    pub m_max0: usize,          // Số láng giềng tối đa ở tầng 0 (thường = 2 * m)
    pub ef_construction: usize, // Độ rộng tìm kiếm khi xây dựng đồ thị (vd: 100)
    pub ml: f32,                // Hệ số chuẩn hóa phân phối tầng: 1.0 / ln(m)
    pub entry_point: Option<usize>,
    pub max_level: usize,
    pub vectors: Vec<Vec<f32>>,
    // layers[node_id][level] = danh sách ID các láng giềng của node_id tại tầng `level`
    pub layers: Vec<Vec<Vec<usize>>>,
}

impl HnswIndex {
    pub fn new(m: usize, ef_construction: usize) -> Self {
        Self {
            m,
            m_max0: m * 2,
            ef_construction,
            ml: 1.0 / (m as f32).ln(),
            entry_point: None,
            max_level: 0,
            vectors: Vec::new(),
            layers: Vec::new(),
        }
    }

    // Chọn tầng tối đa ngẫu nhiên theo phân phối hàm mũ (tầng càng cao càng ít đỉnh)
    fn random_level(&self, rng: &mut StdRng) -> usize {
        let u: f32 = rng.r#gen::<f32>().max(1e-6);
        (-u.ln() * self.ml).floor() as usize
    }

    // Nhảy tham lam (ef = 1) trên 1 tầng để tìm đúng 1 đỉnh gần `query` nhất
    fn greedy_search_layer(&self, query: &[f32], mut curr_id: usize, level: usize) -> (usize, f32) {
        let mut curr_dist = cosine_distance(query, &self.vectors[curr_id]);
        loop {
            let mut improved = false;
            for &neighbor in &self.layers[curr_id][level] {
                let d = cosine_distance(query, &self.vectors[neighbor]);
                if d < curr_dist {
                    curr_dist = d;
                    curr_id = neighbor;
                    improved = true;
                }
            }
            if !improved {
                break;
            }
        }
        (curr_id, curr_dist)
    }

    // Beam Search trên 1 tầng với độ rộng `ef`: trả về danh sách (id, dist) sắp tăng dần
    fn search_layer(
        &self,
        query: &[f32],
        entry_id: usize,
        ef: usize,
        level: usize,
    ) -> Vec<(usize, f32)> {
        let entry_dist = cosine_distance(query, &self.vectors[entry_id]);
        let mut visited = HashSet::with_capacity(ef * 4);
        visited.insert(entry_id);

        let mut candidates = BinaryHeap::new(); // Min-Heap: ưu tiên mở rộng đỉnh gần nhất
        let mut results = BinaryHeap::new(); // Max-Heap: đỉnh xa nhất nằm trên cùng để dễ loại bỏ

        candidates.push(MinDist {
            id: entry_id,
            dist: entry_dist,
        });
        results.push(MaxDist {
            id: entry_id,
            dist: entry_dist,
        });

        while let Some(curr) = candidates.pop() {
            // Nếu ứng viên gần nhất còn xa hơn kết quả xa nhất hiện có (và đã đủ ef) -> dừng!
            if let Some(worst) = results.peek() {
                if curr.dist > worst.dist && results.len() >= ef {
                    break;
                }
            }

            for &neighbor in &self.layers[curr.id][level] {
                if !visited.insert(neighbor) {
                    continue;
                }
                let d = cosine_distance(query, &self.vectors[neighbor]);
                let should_add =
                    results.len() < ef || results.peek().map(|w| d < w.dist).unwrap_or(true);

                if should_add {
                    candidates.push(MinDist {
                        id: neighbor,
                        dist: d,
                    });
                    results.push(MaxDist {
                        id: neighbor,
                        dist: d,
                    });
                    if results.len() > ef {
                        results.pop(); // Loại bỏ điểm xa nhất
                    }
                }
            }
        }

        let mut out: Vec<(usize, f32)> = results.into_iter().map(|x| (x.id, x.dist)).collect();
        out.sort_unstable_by(|a, b| a.1.total_cmp(&b.1));
        out
    }

    // Chèn 1 vector mới vào đồ thị HNSW
    pub fn insert(&mut self, vec: Vec<f32>, rng: &mut StdRng) -> usize {
        let new_id = self.vectors.len();
        let level = self.random_level(rng);
        self.vectors.push(vec);
        self.layers.push(vec![Vec::new(); level + 1]);

        let Some(mut curr_ep) = self.entry_point else {
            self.entry_point = Some(new_id);
            self.max_level = level;
            return new_id;
        };

        let query = self.vectors[new_id].clone();

        // Pha 1: Tụt từ `max_level` xuống `level + 1` bằng Greedy Search (ef = 1)
        if self.max_level > level {
            for l in ((level + 1)..=self.max_level).rev() {
                let (next_ep, _) = self.greedy_search_layer(&query, curr_ep, l);
                curr_ep = next_ep;
            }
        }

        // Pha 2: Từ `min(level, max_level)` xuống tầng 0 -> Beam Search & nối cạnh 2 chiều
        let top_connect = level.min(self.max_level);
        for l in (0..=top_connect).rev() {
            let candidates = self.search_layer(&query, curr_ep, self.ef_construction, l);
            let max_conn = if l == 0 { self.m_max0 } else { self.m };

            let neighbors: Vec<usize> = candidates
                .iter()
                .take(max_conn)
                .map(|&(id, _)| id)
                .collect();
            self.layers[new_id][l] = neighbors.clone();

            // Nối ngược lại từ láng giềng -> new_id và cắt tỉa nếu vượt quá `max_conn`
            for &nb in &neighbors {
                self.layers[nb][l].push(new_id);
                if self.layers[nb][l].len() > max_conn {
                    let nb_vec = &self.vectors[nb];
                    let mut scored: Vec<(usize, f32)> = self.layers[nb][l]
                        .iter()
                        .map(|&id| (id, cosine_distance(nb_vec, &self.vectors[id])))
                        .collect();
                    scored.sort_unstable_by(|a, b| a.1.total_cmp(&b.1));
                    self.layers[nb][l] = scored
                        .into_iter()
                        .take(max_conn)
                        .map(|(id, _)| id)
                        .collect();
                }
            }

            if let Some(&(best_id, _)) = candidates.first() {
                curr_ep = best_id;
            }
        }

        if level > self.max_level {
            self.max_level = level;
            self.entry_point = Some(new_id);
        }

        new_id
    }

    // Tìm Top-K láng giềng gần nhất cho 1 vector truy vấn
    pub fn search(&self, query: &[f32], k: usize, ef_search: usize) -> Vec<(usize, f32)> {
        let Some(mut curr_ep) = self.entry_point else {
            return Vec::new();
        };

        for l in (1..=self.max_level).rev() {
            let (next_ep, _) = self.greedy_search_layer(query, curr_ep, l);
            curr_ep = next_ep;
        }

        let mut res = self.search_layer(query, curr_ep, ef_search.max(k), 0);
        res.truncate(k);
        res
    }
}

// Tìm kiếm Brute-Force chính xác 100% (song song bằng Rayon) để đo Recall@K
fn brute_force_search(vectors: &[Vec<f32>], query: &[f32], k: usize) -> Vec<(usize, f32)> {
    let mut scores: Vec<(usize, f32)> = vectors
        .par_iter()
        .enumerate()
        .map(|(id, v)| (id, cosine_distance(query, v)))
        .collect();
    scores.sort_unstable_by(|a, b| a.1.total_cmp(&b.1));
    scores.truncate(k);
    scores
}

fn main() {
    let num_vectors = 20_000;
    let dim = 64;
    let num_queries = 50;
    let top_k = 10;

    println!("================ MINI-HNSW-VECTORDB (STEP 1: CORE & BENCHMARK) ================");
    let mut rng = StdRng::seed_from_u64(42);

    // 1. Sinh 20.000 vector 64 chiều & xây dựng chỉ mục HNSW (M=16, ef_construction=80)
    let mut index = HnswIndex::new(16, 80);
    let t_build = Instant::now();
    for _ in 0..num_vectors {
        let v: Vec<f32> = (0..dim).map(|_| rng.r#gen::<f32>() * 2.0 - 1.0).collect();
        index.insert(v, &mut rng);
    }
    let build_sec = t_build.elapsed().as_secs_f64();
    println!(
        "[BUILD] Chen {} vectors ({}d) | max_level = {} | Thoi gian: {:.2} s",
        num_vectors, dim, index.max_level, build_sec
    );

    // 2. Sinh 50 vector truy vấn và so sánh HNSW vs Brute-Force (Rayon)
    let queries: Vec<Vec<f32>> = (0..num_queries)
        .map(|_| (0..dim).map(|_| rng.r#gen::<f32>() * 2.0 - 1.0).collect())
        .collect();

    let t_bf = Instant::now();
    let gt_results: Vec<Vec<(usize, f32)>> = queries
        .iter()
        .map(|q| brute_force_search(&index.vectors, q, top_k))
        .collect();
    let bf_ms = t_bf.elapsed().as_secs_f64() * 1000.0;

    let ef_search = 64;
    let t_hnsw = Instant::now();
    let hnsw_results: Vec<Vec<(usize, f32)>> = queries
        .iter()
        .map(|q| index.search(q, top_k, ef_search))
        .collect();
    let hnsw_ms = t_hnsw.elapsed().as_secs_f64() * 1000.0;

    // 3. Tính Recall@10 (tỷ lệ kết quả HNSW trùng khớp với Brute-Force chính xác 100%)
    let mut total_hits = 0usize;
    for (gt, ann) in gt_results.iter().zip(hnsw_results.iter()) {
        let gt_set: HashSet<usize> = gt.iter().map(|&(id, _)| id).collect();
        total_hits += ann.iter().filter(|&&(id, _)| gt_set.contains(&id)).count();
    }
    let recall = total_hits as f64 / (num_queries * top_k) as f64 * 100.0;

    println!("-------------------------------------------------------------------------------");
    println!(
        "[BRUTE-FORCE (Rayon)] {} queries -> {:>6.2} ms ({:.3} ms/query)",
        num_queries,
        bf_ms,
        bf_ms / num_queries as f64
    );
    println!(
        "[HNSW (ef={:<2})]        {} queries -> {:>6.2} ms ({:.3} ms/query) | Nhanh hon {:.1}x",
        ef_search,
        num_queries,
        hnsw_ms,
        hnsw_ms / num_queries as f64,
        bf_ms / hnsw_ms.max(0.001)
    );
    println!("[ACCURACY] Recall@{} = {:.2}%", top_k, recall);
    println!("===============================================================================");
}

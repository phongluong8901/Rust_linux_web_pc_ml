use std::collections::HashMap;
use std::time::Instant;

// =========================================================================
// PHẦN 1: CẤU TRÚC BYTE-LEVEL BPE TOKENIZER
// - `merges`: lưu danh sách luật gộp theo thứ tự huấn luyện: ((id1, id2), new_id)
// - `vocab` : ánh xạ ngược từ token ID -> chuỗi byte gốc (Vec<u8>) để giải mã / hiển thị
// =========================================================================
pub struct BpeTokenizer {
    pub merges: Vec<((u32, u32), u32)>,
    pub vocab: HashMap<u32, Vec<u8>>,
}

impl BpeTokenizer {
    // Khởi tạo từ điển cơ sở gồm 256 byte UTF-8 (0..=255)
    pub fn new() -> Self {
        let mut vocab = HashMap::with_capacity(256);
        for b in 0..=255u32 {
            vocab.insert(b, vec![b as u8]);
        }
        Self {
            merges: Vec::new(),
            vocab,
        }
    }

    // ---------------------------------------------------------------------
    // HÀM 1: ĐẾM TẦN SUẤT MỌI CẶP TOKEN LIỀN KỀ TRONG CHUỖI `ids`
    // Ví dụ: [1, 2, 3, 1, 2] -> {(1, 2): 2, (2, 3): 1, (3, 1): 1}
    // ---------------------------------------------------------------------
    fn get_pair_stats(ids: &[u32]) -> HashMap<(u32, u32), usize> {
        let mut counts = HashMap::new();
        for pair in ids.windows(2) {
            *counts.entry((pair[0], pair[1])).or_insert(0) += 1;
        }
        counts
    }

    // ---------------------------------------------------------------------
    // HÀM 2: THAY THẾ TOÀN BỘ CẶP `pair` TRONG `ids` BẰNG `new_id`
    // Ví dụ: merge([1, 2, 3, 1, 2], (1, 2), 256) -> [256, 3, 256]
    // ---------------------------------------------------------------------
    fn merge_pair(ids: &[u32], pair: (u32, u32), new_id: u32) -> Vec<u32> {
        let mut new_ids = Vec::with_capacity(ids.len());
        let mut i = 0;
        while i < ids.len() {
            // Nếu vị trí hiện tại và vị trí kế tiếp khớp đúng `pair` -> gộp thành `new_id`
            if i + 1 < ids.len() && ids[i] == pair.0 && ids[i + 1] == pair.1 {
                new_ids.push(new_id);
                i += 2; // Nhảy qua cả 2 phần tử đã gộp
            } else {
                new_ids.push(ids[i]);
                i += 1;
            }
        }
        new_ids
    }

    // ---------------------------------------------------------------------
    // HÀM 3: HUẤN LUYỆN BPE TỪ VĂN BẢN THÔ ĐỂ ĐẠT `target_vocab_size`
    // Số lần gộp = target_vocab_size - 256
    // ---------------------------------------------------------------------
    pub fn train(&mut self, text: &str, target_vocab_size: usize) {
        assert!(
            target_vocab_size >= 256,
            "vocab_size toi thieu phai la 256 (du 256 byte co so)"
        );

        let num_merges = target_vocab_size - 256;

        // 1. Chuyển toàn bộ chuỗi UTF-8 thành dãy token ID ban đầu (0..=255)
        let mut ids: Vec<u32> = text.as_bytes().iter().map(|&b| b as u32).collect();
        let initial_len = ids.len();

        println!(
            "[TRAIN] Chuoi goc: {} bytes | Muc tieu: {} merges (vocab_size = {})",
            initial_len, num_merges, target_vocab_size
        );
        println!("---------------------------------------------------------------------");

        for step in 0..num_merges {
            let stats = Self::get_pair_stats(&ids);

            // Tìm cặp có tần suất cao nhất (nếu hòa nhau thì chọn cặp có ID nhỏ hơn để ổn định)
            let best = stats
                .into_iter()
                .max_by(|(p1, c1), (p2, c2)| c1.cmp(c2).then_with(|| p2.cmp(p1)));

            let Some((best_pair, count)) = best else {
                println!("[STOP] Het cap de gop o buoc {step}.");
                break;
            };

            // Nếu cặp phổ biến nhất chỉ xuất hiện 1 lần -> không còn gì để nén nữa
            if count < 2 {
                println!("[STOP] Khong con cap nao lap >= 2 lan (dung tai buoc {step}).");
                break;
            }

            let new_id = 256 + step as u32;

            // Gộp cặp trong chuỗi hiện tại
            ids = Self::merge_pair(&ids, best_pair, new_id);

            // Lưu luật gộp & ghép chuỗi byte tương ứng vào bảng từ điển `vocab`
            self.merges.push((best_pair, new_id));
            let mut merged_bytes = self.vocab[&best_pair.0].clone();
            merged_bytes.extend_from_slice(&self.vocab[&best_pair.1]);
            self.vocab.insert(new_id, merged_bytes);

            // In 15 luật gộp đầu tiên và 5 luật cuối để quan sát quá trình học từ
            if step < 15 || step >= num_merges.saturating_sub(5) {
                let s0 = String::from_utf8_lossy(&self.vocab[&best_pair.0]);
                let s1 = String::from_utf8_lossy(&self.vocab[&best_pair.1]);
                let s_new = String::from_utf8_lossy(&self.vocab[&new_id]);
                println!(
                    "  Merge {:>3}: ({:>3}, {:>3}) -> {:>3} | {:>5}x | {:?} + {:?} = {:?}",
                    step + 1,
                    best_pair.0,
                    best_pair.1,
                    new_id,
                    count,
                    s0,
                    s1,
                    s_new
                );
            } else if step == 15 {
                println!("  ...");
            }
        }

        let ratio = initial_len as f64 / ids.len().max(1) as f64;
        println!("---------------------------------------------------------------------");
        println!(
            "[RESULT] {} bytes -> {} tokens (Ty le nen: {:.2}x | Vocab thuc te: {})",
            initial_len,
            ids.len(),
            ratio,
            self.vocab.len()
        );
    }
}

fn main() {
    // Tập văn bản mẫu song ngữ (Anh + Việt + thuật ngữ Rust/ML) lặp đủ cấu trúc để BPE học từ
    let corpus = "\
        Rust is fast, memory-safe, and great for machine learning. \
        Machine learning in Rust uses zero-copy tensors and fast tokenizers. \
        Byte-Pair Encoding (BPE) is the core tokenizer algorithm behind GPT and LLaMA. \
        Học máy bằng Rust rất nhanh và an toàn bộ nhớ. \
        Thuật toán Byte-Pair Encoding tự động gom các cặp byte phổ biến thành token mới. \
        Rust tokenizer chạy nhanh hơn Python rất nhiều nhờ biên dịch mã máy. \
    "
    .repeat(12);

    println!("================ BPE-TOKENIZER-FROM-SCRATCH (STEP 1) ================");
    let t0 = Instant::now();

    let mut tokenizer = BpeTokenizer::new();
    // Huấn luyện 60 luật gộp mới -> vocab_size = 256 + 60 = 316
    tokenizer.train(&corpus, 316);

    println!(
        "Thoi gian huan luyen: {:.2} ms",
        t0.elapsed().as_secs_f64() * 1000.0
    );
    println!("=====================================================================");
}

// 4. Chạy và kiểm chứng trên PowerShell
// cargo run --release

// Sang Bước 2 (bước cuối của bpe-tokenizer-from-scratch): hoàn thiện encode, decode, lưu/nạp bộ luật gộp ra file (bpe_merges.txt), và kiểm chứng khôi phục chính xác 100% văn bản mới (kể cả tiếng Việt có dấu và ký tự chưa từng thấy lúc huấn luyện).

// Trước khi đọc code, bạn chỉ cần nắm 3 ý cốt lõi của Bước 2:

// Thứ tự ưu tiên khi encode (cực kỳ quan trọng):
// Khi mã hóa một chuỗi mới, ta biến nó thành dãy byte ban đầu [0..=255].
// Ở mỗi vòng lặp, ta tìm trong tất cả các cặp liền kề (ids[i], ids[i+1]) xem cặp nào có trong bảng merge_ranks với thứ tự nhỏ nhất (tức là được học sớm nhất lúc huấn luyện), rồi gộp toàn bộ cặp đó trước. Lặp lại cho đến khi không còn cặp nào nằm trong bảng merges nữa.
// Giải mã decode an toàn với UTF-8 đa byte:
// Mỗi ký tự tiếng Việt có dấu (như ệ, ư) chiếm 2–3 byte UTF-8. Khi giải mã, ta nối toàn bộ byte của các token vào 1 Vec<u8> duy nhất trước, rồi mới gọi String::from_utf8_lossy(&bytes) một lần cuối cùng — nhờ đó không bao giờ bị vỡ font ngay cả khi 1 ký tự bị tách đôi qua 2 token khác nhau.
// Lưu/Nạp gọn nhẹ (bpe_merges.txt):
// Chỉ cần lưu danh sách id1 id2 new_id (mỗi dòng 1 luật gộp). Khi nạp lại, ta khởi tạo 256 byte gốc rồi phát lại từng dòng để tái tạo 100% bảng vocab và merge_ranks.

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, BufRead, BufReader, Write};
use std::time::Instant;

// =========================================================================
// PHẦN 1: CẤU TRÚC BYTE-LEVEL BPE TOKENIZER HOÀN CHỈNH
// - `merges`     : danh sách luật gộp theo đúng thứ tự huấn luyện
// - `merge_ranks`: tra cứu nhanh O(1) từ cặp (a, b) -> new_id (ID càng nhỏ = ưu tiên càng cao)
// - `vocab`      : ánh xạ ngược từ token ID -> chuỗi byte gốc (Vec<u8>) để decode
// =========================================================================
pub struct BpeTokenizer {
    pub merges: Vec<((u32, u32), u32)>,
    pub merge_ranks: HashMap<(u32, u32), u32>,
    pub vocab: HashMap<u32, Vec<u8>>,
}

impl BpeTokenizer {
    pub fn new() -> Self {
        let mut vocab = HashMap::with_capacity(256);
        for b in 0..=255u32 {
            vocab.insert(b, vec![b as u8]);
        }
        Self {
            merges: Vec::new(),
            merge_ranks: HashMap::new(),
            vocab,
        }
    }

    fn get_pair_stats(ids: &[u32]) -> HashMap<(u32, u32), usize> {
        let mut counts = HashMap::new();
        for pair in ids.windows(2) {
            *counts.entry((pair[0], pair[1])).or_insert(0) += 1;
        }
        counts
    }

    fn merge_pair(ids: &[u32], pair: (u32, u32), new_id: u32) -> Vec<u32> {
        let mut new_ids = Vec::with_capacity(ids.len());
        let mut i = 0;
        while i < ids.len() {
            if i + 1 < ids.len() && ids[i] == pair.0 && ids[i + 1] == pair.1 {
                new_ids.push(new_id);
                i += 2;
            } else {
                new_ids.push(ids[i]);
                i += 1;
            }
        }
        new_ids
    }

    // ---------------------------------------------------------------------
    // 1. HUẤN LUYỆN BPE (TRAIN)
    // ---------------------------------------------------------------------
    pub fn train(&mut self, text: &str, target_vocab_size: usize) {
        assert!(target_vocab_size >= 256, "vocab_size toi thieu la 256");
        let num_merges = target_vocab_size - 256;
        let mut ids: Vec<u32> = text.as_bytes().iter().map(|&b| b as u32).collect();

        for step in 0..num_merges {
            let stats = Self::get_pair_stats(&ids);
            let best = stats
                .into_iter()
                .max_by(|(p1, c1), (p2, c2)| c1.cmp(c2).then_with(|| p2.cmp(p1)));

            let Some((best_pair, count)) = best else {
                break;
            };
            if count < 2 {
                break;
            }

            let new_id = 256 + step as u32;
            ids = Self::merge_pair(&ids, best_pair, new_id);
            self.register_merge(best_pair, new_id);
        }
    }

    // Đăng ký 1 luật gộp vào cả 3 bảng: `merges`, `merge_ranks`, `vocab`
    fn register_merge(&mut self, pair: (u32, u32), new_id: u32) {
        self.merges.push((pair, new_id));
        self.merge_ranks.insert(pair, new_id);

        let mut merged_bytes = self.vocab[&pair.0].clone();
        merged_bytes.extend_from_slice(&self.vocab[&pair.1]);
        self.vocab.insert(new_id, merged_bytes);
    }

    // ---------------------------------------------------------------------
    // 2. [M] MÃ HÓA VĂN BẢN MỚI THÀNH DÃY TOKEN ID (`encode`)
    // Luôn chọn cặp liền kề có `new_id` NHỎ NHẤT (được học sớm nhất) để gộp trước!
    // ---------------------------------------------------------------------
    pub fn encode(&self, text: &str) -> Vec<u32> {
        let mut ids: Vec<u32> = text.as_bytes().iter().map(|&b| b as u32).collect();

        while ids.len() >= 2 {
            // Tìm trong các cặp hiện có trên chuỗi `ids`, cặp nào nằm trong `merge_ranks`
            // với `new_id` nhỏ nhất (tức độ ưu tiên cao nhất)
            let best_merge = ids
                .windows(2)
                .filter_map(|w| {
                    let pair = (w[0], w[1]);
                    self.merge_ranks.get(&pair).map(|&new_id| (pair, new_id))
                })
                .min_by_key(|&(_, new_id)| new_id);

            match best_merge {
                Some((pair, new_id)) => {
                    ids = Self::merge_pair(&ids, pair, new_id);
                }
                None => break, // Không còn cặp nào gộp được nữa -> hoàn tất!
            }
        }
        ids
    }

    // ---------------------------------------------------------------------
    // 3. [M] GIẢI MÃ DÃY TOKEN ID NGƯỢC VỀ CHUỖI UTF-8 (`decode`)
    // Nối toàn bộ byte trước rồi mới chuyển sang String để an toàn 100% với tiếng Việt
    // ---------------------------------------------------------------------
    pub fn decode(&self, ids: &[u32]) -> String {
        let mut bytes = Vec::with_capacity(ids.len() * 2);
        for id in ids {
            if let Some(chunk) = self.vocab.get(id) {
                bytes.extend_from_slice(chunk);
            }
        }
        String::from_utf8_lossy(&bytes).into_owned()
    }

    // ---------------------------------------------------------------------
    // 4. [M] LƯU & NẠP BỘ TỪ ĐIỂN BPE RA FILE `bpe_merges.txt`
    // ---------------------------------------------------------------------
    pub fn save(&self, path: &str) -> io::Result<()> {
        let mut file = File::create(path)?;
        for &((a, b), new_id) in &self.merges {
            writeln!(file, "{a} {b} {new_id}")?;
        }
        Ok(())
    }

    pub fn load(path: &str) -> io::Result<Self> {
        let file = File::open(path)?;
        let reader = BufReader::new(file);
        let mut tok = Self::new();

        for line in reader.lines() {
            let line = line?;
            let parts: Vec<u32> = line
                .split_whitespace()
                .filter_map(|s| s.parse::<u32>().ok())
                .collect();
            if parts.len() == 3 {
                tok.register_merge((parts[0], parts[1]), parts[2]);
            }
        }
        Ok(tok)
    }
}

fn main() -> io::Result<()> {
    let model_file = "bpe_merges.txt";

    // 1. Huấn luyện trên tập văn bản song ngữ Anh - Việt
    let corpus = "\
        Rust is fast, memory-safe, and great for machine learning. \
        Machine learning in Rust uses zero-copy tensors and fast tokenizers. \
        Byte-Pair Encoding (BPE) is the core tokenizer algorithm behind GPT and LLaMA. \
        Học máy bằng Rust rất nhanh và an toàn bộ nhớ. \
        Thuật toán Byte-Pair Encoding tự động gom các cặp byte phổ biến thành token mới. \
        Rust tokenizer chạy nhanh hơn Python rất nhiều nhờ biên dịch mã máy. \
    "
    .repeat(12);

    println!("================ BPE-TOKENIZER-FROM-SCRATCH (STEP 2) ================");
    let mut trainer = BpeTokenizer::new();
    trainer.train(&corpus, 330);
    trainer.save(model_file)?;
    println!(
        "[SAVED] Da luu {} luat gop (vocab_size = {}) -> '{}'",
        trainer.merges.len(),
        trainer.vocab.len(),
        model_file
    );

    // 2. Nạp lại Tokenizer mới hoàn toàn từ file đĩa để kiểm chứng
    let tokenizer = BpeTokenizer::load(model_file)?;
    println!(
        "[LOADED] Da nap lai BpeTokenizer tu '{}' thanh cong!",
        model_file
    );
    println!("---------------------------------------------------------------------");

    // 3. Kiểm chứng Round-trip (encode -> decode) trên các câu MỚI (chưa có trong corpus)
    //    Bao gồm cả tiếng Anh, tiếng Việt có dấu, ký tự lạ và Emoji!
    let test_sentences = [
        "Rust machine learning tokenizer is super fast!",
        "Học máy bằng Rust và thuật toán Byte-Pair Encoding.",
        "Unseen symbols: 2026 @#$% 🚀🦀 (0% <UNK>!)",
    ];

    for (idx, &sentence) in test_sentences.iter().enumerate() {
        let t0 = Instant::now();
        let token_ids = tokenizer.encode(sentence);
        let decoded = tokenizer.decode(&token_ids);
        let elapsed_us = t0.elapsed().as_micros();

        let orig_bytes = sentence.len();
        let ratio = orig_bytes as f64 / token_ids.len().max(1) as f64;
        let exact_match = decoded == sentence;

        // Hiển thị từng mảnh token để thấy BPE cắt từ thế nào
        let pieces: Vec<String> = token_ids
            .iter()
            .map(|id| format!("{:?}", String::from_utf8_lossy(&tokenizer.vocab[id])))
            .collect();

        println!("Test #{}: \"{}\"", idx + 1, sentence);
        println!(
            "  Bytes: {:>2} -> Tokens: {:>2} (Nen: {:.2}x) | {:>4} us | Exact Match: {}",
            orig_bytes,
            token_ids.len(),
            ratio,
            elapsed_us,
            if exact_match { "OK (100%)" } else { "FAIL" }
        );
        println!("  Pieces: [{}]", pieces.join(", "));
        println!();
    }

    println!("=====================================================================");
    Ok(())
}

// 3. Chạy và kiểm chứng trên PowerShell
// cargo run --release

// Bạn sẽ thấy cả 3 câu test (kể cả câu chứa emoji 🚀🦀 và ký tự chưa từng xuất hiện lúc train) đều đạt Exact Match: OK (100%) mà không bao giờ sinh lỗi <UNK>, đồng thời các từ quen thuộc như "Rust", "machine", "learning", "Học máy" được nén gọn thành từng token riêng.

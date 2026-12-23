use std::collections::HashMap;
use std::error::Error;
use std::path::Path;
use std::time::Instant;
use tokenizers::Tokenizer;

// =========================================================================
// PHẦN 1: NHÃN BIO CHUẨN CHO BÀI TOÁN NER (CoNLL-2003 / BERT-NER)
// =========================================================================
const NER_LABELS: &[&str] = &[
    "O",     // 0: Không phải thực thể
    "B-PER", // 1: Bắt đầu tên người (Person)
    "I-PER", // 2: Tiếp theo tên người
    "B-ORG", // 3: Bắt đầu tên tổ chức (Organization)
    "I-ORG", // 4: Tiếp theo tên tổ chức
    "B-LOC", // 5: Bắt đầu địa điểm (Location)
    "I-LOC", // 6: Tiếp theo địa điểm
];

#[derive(Debug, Clone)]
pub struct Entity {
    pub text: String,
    pub label: String, // "PER", "ORG", "LOC"
    pub start_token: usize,
    pub end_token: usize,
}

// =========================================================================
// PHẦN 2: CẤU TRÚC BATCH ĐẦU VÀO CHO BERT / DEBERTA ([B, max_len])
// =========================================================================
#[derive(Debug)]
pub struct EncodedBatch {
    pub batch_size: usize,
    pub seq_len: usize,
    pub input_ids: Vec<i64>,
    pub attention_mask: Vec<i64>,
    pub tokens: Vec<Vec<String>>,
}

// Nếu có file `tokenizer.json` của Hugging Face thì nạp thật;
// Nếu chưa có thì tách từ theo khoảng trắng/dấu câu để chạy kiểm chứng ngay!
fn encode_batch(sentences: &[&str], tokenizer_path: &str) -> Result<EncodedBatch, Box<dyn Error>> {
    let mut all_tokens: Vec<Vec<String>> = Vec::with_capacity(sentences.len());
    let mut all_ids: Vec<Vec<i64>> = Vec::with_capacity(sentences.len());

    if Path::new(tokenizer_path).exists() {
        let tok = Tokenizer::from_file(tokenizer_path)
            .map_err(|e| format!("Loi nap tokenizer.json: {e}"))?;
        for &s in sentences {
            let enc = tok
                .encode(s, true)
                .map_err(|e| format!("Loi encode: {e}"))?;
            all_tokens.push(enc.get_tokens().to_vec());
            all_ids.push(enc.get_ids().iter().map(|&id| id as i64).collect());
        }
    } else {
        // Fallback khi chưa có `tokenizer.json`: tạo vocab tạm & thêm [CLS], [SEP]
        let mut temp_vocab: HashMap<String, i64> = HashMap::new();
        temp_vocab.insert("[PAD]".into(), 0);
        temp_vocab.insert("[CLS]".into(), 101);
        temp_vocab.insert("[SEP]".into(), 102);
        let mut next_id = 1000i64;

        for &s in sentences {
            let mut toks = vec!["[CLS]".to_string()];
            for w in s.split_whitespace() {
                let clean = w.trim_matches(|c: char| matches!(c, ',' | '.' | '!' | '?'));
                if !clean.is_empty() {
                    toks.push(clean.to_string());
                }
            }
            toks.push("[SEP]".to_string());

            let ids: Vec<i64> = toks
                .iter()
                .map(|t| {
                    *temp_vocab.entry(t.clone()).or_insert_with(|| {
                        let id = next_id;
                        next_id += 1;
                        id
                    })
                })
                .collect();

            all_tokens.push(toks);
            all_ids.push(ids);
        }
    }

    // Pad toàn bộ câu trong batch về cùng chiều dài `max_len`
    let max_len = all_ids.iter().map(|v| v.len()).max().unwrap_or(0);
    let batch_size = sentences.len();

    let mut input_ids = vec![0i64; batch_size * max_len];
    let mut attention_mask = vec![0i64; batch_size * max_len];

    for (b, ids) in all_ids.iter().enumerate() {
        for (t, &id) in ids.iter().enumerate() {
            input_ids[b * max_len + t] = id;
            attention_mask[b * max_len + t] = 1;
        }
    }

    Ok(EncodedBatch {
        batch_size,
        seq_len: max_len,
        input_ids,
        attention_mask,
        tokens: all_tokens,
    })
}

// =========================================================================
// PHẦN 3: THUẬT TOÁN BIO DECODER (GOM CÁC TOKEN B-X / I-X THÀNH THỰC THỂ)
// =========================================================================
fn decode_bio_entities(tokens: &[String], label_ids: &[usize]) -> Vec<Entity> {
    let mut entities = Vec::new();
    let mut current_label: Option<String> = None;
    let mut current_words: Vec<String> = Vec::new();
    let mut start_idx = 0usize;

    let flush = |entities: &mut Vec<Entity>,
                 current_label: &mut Option<String>,
                 current_words: &mut Vec<String>,
                 start_idx: usize,
                 end_idx: usize| {
        if let Some(lbl) = current_label.take() {
            if !current_words.is_empty() {
                entities.push(Entity {
                    text: current_words.join(" "),
                    label: lbl,
                    start_token: start_idx,
                    end_token: end_idx,
                });
                current_words.clear();
            }
        }
    };

    for (i, (tok, &lbl_id)) in tokens.iter().zip(label_ids.iter()).enumerate() {
        // Bỏ qua token đặc biệt của BERT
        if matches!(tok.as_str(), "[CLS]" | "[SEP]" | "[PAD]") {
            flush(
                &mut entities,
                &mut current_label,
                &mut current_words,
                start_idx,
                i,
            );
            continue;
        }

        let tag = NER_LABELS.get(lbl_id).copied().unwrap_or("O");
        if let Some(ent_type) = tag.strip_prefix("B-") {
            flush(
                &mut entities,
                &mut current_label,
                &mut current_words,
                start_idx,
                i,
            );
            current_label = Some(ent_type.to_string());
            current_words.push(tok.trim_start_matches("##").to_string());
            start_idx = i;
        } else if let Some(ent_type) = tag.strip_prefix("I-") {
            if current_label.as_deref() == Some(ent_type) {
                current_words.push(tok.trim_start_matches("##").to_string());
            } else {
                // Nếu I-X xuất hiện lẻ loi không có B-X trước -> coi như thực thể mới
                flush(
                    &mut entities,
                    &mut current_label,
                    &mut current_words,
                    start_idx,
                    i,
                );
                current_label = Some(ent_type.to_string());
                current_words.push(tok.trim_start_matches("##").to_string());
                start_idx = i;
            }
        } else {
            flush(
                &mut entities,
                &mut current_label,
                &mut current_words,
                start_idx,
                i,
            );
        }
    }
    flush(
        &mut entities,
        &mut current_label,
        &mut current_words,
        start_idx,
        tokens.len(),
    );

    entities
}

fn main() -> Result<(), Box<dyn Error>> {
    let tokenizer_path = "tokenizer.json";
    let sentences = [
        "Elon Musk visited Hanoi and met OpenAI engineers.",
        "Google DeepMind launched Gemini in London today.",
    ];

    println!("================ FAST-NER-CLASSIFIER (STEP 1) ================");
    let t0 = Instant::now();
    let batch = encode_batch(&sentences, tokenizer_path)?;
    println!(
        "[TOKENIZE] Batch size = {} | max_len = {} | {:.3} ms",
        batch.batch_size,
        batch.seq_len,
        t0.elapsed().as_secs_f64() * 1000.0
    );

    // Gán nhãn BIO mẫu cho từng câu để kiểm chứng hàm `decode_bio_entities`
    // Câu 1: [CLS] Elon(B-PER) Musk(I-PER) visited(O) Hanoi(B-LOC) and(O) met(O) OpenAI(B-ORG) engineers(O) [SEP]
    // Câu 2: [CLS] Google(B-ORG) DeepMind(I-ORG) launched(O) Gemini(O) in(O) London(B-LOC) today(O) [SEP]
    let demo_label_ids = [
        vec![0, 1, 2, 0, 5, 0, 0, 3, 0, 0],
        vec![0, 3, 4, 0, 0, 0, 5, 0, 0],
    ];

    println!("--------------------------------------------------------------");
    for (i, &sent) in sentences.iter().enumerate() {
        let entities = decode_bio_entities(&batch.tokens[i], &demo_label_ids[i]);
        println!("Cau #{}: \"{}\"", i + 1, sent);
        for e in entities {
            println!(
                "  -> [{:<3}] \"{}\" (tokens {}..{})",
                e.label, e.text, e.start_token, e.end_token
            );
        }
    }
    println!("==============================================================");
    Ok(())
}

// 4. Chạy và kiểm chứng trên PowerShell
// cargo run --release

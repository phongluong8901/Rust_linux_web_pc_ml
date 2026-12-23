use candle_core::{Device, Result, Tensor};
use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};
use serde::Deserialize;
use std::time::Instant;

// =========================================================================
// PHẦN 1: STRUCT ĐÍCH CẦN ÉP LLM SINH ĐÚNG JSON SCHEMA
// Mục tiêu: {"name":"<string>","age":<int>,"active":<bool>}
// =========================================================================
#[derive(Debug, Deserialize)]
struct UserProfile {
    name: String,
    age: u32,
    active: bool,
}

// =========================================================================
// PHẦN 2: BỘ TỪ ĐIỂN (VOCAB) MÔ PHỎNG TOKENIZER CỦA LLM
// Bao gồm cả token hợp lệ cho JSON lẫn token "rác/gây nhiễu" để kiểm chứng Masking!
// =========================================================================
const VOCAB: &[&str] = &[
    "<eos>",       // 0
    "{",           // 1
    "}",           // 2
    "\"name\":",   // 3
    "\"age\":",    // 4
    "\"active\":", // 5
    ",",           // 6
    "\"",          // 7
    "Alice",       // 8
    "Bob",         // 9
    "Phong",       // 10
    "25",          // 11
    "28",          // 12
    "31",          // 13
    "true",        // 14
    "false",       // 15
    "INVALID!!!",  // 16 - Token rác (nếu lọt vào sẽ làm hỏng JSON ngay!)
    "SELECT *",    // 17 - Token rác
    "???",         // 18 - Token rác
];

// =========================================================================
// PHẦN 3: MÁY TRẠNG THÁI HỮU HẠN (FSM) CHO JSON SCHEMA `UserProfile`
// =========================================================================
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum JsonState {
    ExpectOpenBrace,  // Chỉ cho phép: "{"
    ExpectNameKey,    // Chỉ cho phép: "\"name\":"
    ExpectNameQuote1, // Chỉ cho phép: "\""
    ExpectNameVal,    // Chỉ cho phép: "Alice" | "Bob" | "Phong"
    ExpectNameQuote2, // Chỉ cho phép: "\""
    ExpectComma1,     // Chỉ cho phép: ","
    ExpectAgeKey,     // Chỉ cho phép: "\"age\":"
    ExpectAgeVal,     // Chỉ cho phép: "25" | "28" | "31"
    ExpectComma2,     // Chỉ cho phép: ","
    ExpectActiveKey,  // Chỉ cho phép: "\"active\":"
    ExpectActiveVal,  // Chỉ cho phép: "true" | "false"
    ExpectCloseBrace, // Chỉ cho phép: "}"
    Done,             // Chỉ cho phép: "<eos>"
}

struct JsonGrammarFsm {
    state: JsonState,
}

impl JsonGrammarFsm {
    fn new() -> Self {
        Self {
            state: JsonState::ExpectOpenBrace,
        }
    }

    // Trả về danh sách token ID ĐƯỢC PHÉP xuất hiện ở trạng thái hiện tại
    fn allowed_token_ids(&self) -> &'static [usize] {
        match self.state {
            JsonState::ExpectOpenBrace => &[1],
            JsonState::ExpectNameKey => &[3],
            JsonState::ExpectNameQuote1 => &[7],
            JsonState::ExpectNameVal => &[8, 9, 10],
            JsonState::ExpectNameQuote2 => &[7],
            JsonState::ExpectComma1 => &[6],
            JsonState::ExpectAgeKey => &[4],
            JsonState::ExpectAgeVal => &[11, 12, 13],
            JsonState::ExpectComma2 => &[6],
            JsonState::ExpectActiveKey => &[5],
            JsonState::ExpectActiveVal => &[14, 15],
            JsonState::ExpectCloseBrace => &[2],
            JsonState::Done => &[0],
        }
    }

    // Chuyển sang trạng thái tiếp theo sau khi LLM chọn xong 1 token hợp lệ
    fn advance(&mut self) {
        self.state = match self.state {
            JsonState::ExpectOpenBrace => JsonState::ExpectNameKey,
            JsonState::ExpectNameKey => JsonState::ExpectNameQuote1,
            JsonState::ExpectNameQuote1 => JsonState::ExpectNameVal,
            JsonState::ExpectNameVal => JsonState::ExpectNameQuote2,
            JsonState::ExpectNameQuote2 => JsonState::ExpectComma1,
            JsonState::ExpectComma1 => JsonState::ExpectAgeKey,
            JsonState::ExpectAgeKey => JsonState::ExpectAgeVal,
            JsonState::ExpectAgeVal => JsonState::ExpectComma2,
            JsonState::ExpectComma2 => JsonState::ExpectActiveKey,
            JsonState::ExpectActiveKey => JsonState::ExpectActiveVal,
            JsonState::ExpectActiveVal => JsonState::ExpectCloseBrace,
            JsonState::ExpectCloseBrace => JsonState::Done,
            JsonState::Done => JsonState::Done,
        };
    }

    fn is_done(&self) -> bool {
        self.state == JsonState::Done
    }
}

// =========================================================================
// PHẦN 4: LOGIT MASKER (CHE -INF TOÀN BỘ TOKEN VI PHẠM NGỮ PHÁP TRÊN CANDLE)
// =========================================================================
fn apply_grammar_mask(logits: &Tensor, allowed_ids: &[usize], device: &Device) -> Result<Tensor> {
    let vocab_size = logits.dim(0)?;
    let mut mask = vec![f32::NEG_INFINITY; vocab_size];
    for &id in allowed_ids {
        if id < vocab_size {
            mask[id] = 0.0; // Giữ nguyên logit gốc của các token hợp lệ
        }
    }
    let mask_tensor = Tensor::from_vec(mask, (vocab_size,), device)?;
    logits + mask_tensor
}

// Chọn token có logit cao nhất (Greedy) sau khi đã áp dụng mặt nạ ngữ pháp
fn argmax_token(logits: &Tensor) -> Result<usize> {
    let vals = logits.to_vec1::<f32>()?;
    let (best_id, _) = vals
        .iter()
        .enumerate()
        .max_by(|a, b| a.1.total_cmp(b.1))
        .unwrap_or((0, &0.0));
    Ok(best_id)
}

fn main() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let device = Device::Cpu;
    let mut rng = StdRng::seed_from_u64(2026);
    let vocab_size = VOCAB.len();

    println!("================ STRUCTURED-JSON-DECODER (STEP 1: FSM & MASKING) ================");
    let t0 = Instant::now();

    // Chạy 3 lần với logits hoàn toàn ngẫu nhiên (kể cả khi token rác có logit rất cao = +99.0!)
    for run in 1..=3 {
        let mut fsm = JsonGrammarFsm::new();
        let mut output = String::new();

        while !fsm.is_done() {
            // 1. Giả lập logits thô từ LLM: cố tình đẩy điểm token rác ("INVALID!!!") lên +99.0
            let mut raw_logits: Vec<f32> = (0..vocab_size)
                .map(|_| rng.r#gen::<f32>() * 5.0 - 2.5)
                .collect();
            raw_logits[16] = 99.0; // Nếu không có Grammar Mask, LLM chắc chắn sẽ chọn "INVALID!!!"

            let logits_tensor = Tensor::from_vec(raw_logits, (vocab_size,), &device)?;

            // 2. Áp dụng Grammar-Constrained Logit Masking (-inf cho mọi token sai cú pháp)
            let allowed = fsm.allowed_token_ids();
            let masked_logits = apply_grammar_mask(&logits_tensor, allowed, &device)?;

            // 3. Lấy mẫu token hợp lệ và cập nhật trạng thái FSM
            let next_id = argmax_token(&masked_logits)?;
            output.push_str(VOCAB[next_id]);
            fsm.advance();
        }

        // 4. Kiểm chứng bằng `serde_json`: phải parse thành công 100% vào struct `UserProfile`!
        let parsed: UserProfile = serde_json::from_str(&output)?;
        println!("Run #{run}:");
        println!("  Raw JSON : {output}");
        println!("  Parsed   : {parsed:?}  [serde_json: OK 100%]");
    }

    println!("---------------------------------------------------------------------------------");
    println!(
        "Hoan tat 3 lan giai ma co rang buoc ngu phap trong {:.3} ms!",
        t0.elapsed().as_secs_f64() * 1000.0
    );
    println!("=================================================================================");
    Ok(())
}

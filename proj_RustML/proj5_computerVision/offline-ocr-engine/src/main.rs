// Sang Bước 2 (bước cuối của offline-ocr-engine): ghép hoàn chỉnh Giai đoạn 2 — Text Recognition (CRNN / SVTR) và tự cài đặt thuật toán CTC Greedy Decoder để đọc chữ từ từng khung ảnh vừa cắt ra.

// Trước khi đọc code, bạn chỉ cần nắm 3 ý cốt lõi của Giai đoạn 2:

// Cắt & Tiền xử lý cho CRNN/SVTR ([1, 3, 48, 320]):
// Từ mỗi TextBox ở Bước 1, ta cắt (crop) vùng ảnh tương ứng, thu phóng giữ nguyên tỷ lệ sao cho chiều cao cố định 48px (chuẩn PP-OCRv4), phần chiều rộng còn thiếu thì đệm (padding) sang bên phải cho đủ 320px, rồi chuẩn hóa pixel về [-1.0, 1.0] theo công thức (p / 255.0 - 0.5) / 0.5.
// Đầu ra của mạng CRNN/SVTR là chuỗi theo thời gian [1, T, V]:
// Mạng không xuất thẳng 1 chuỗi ký tự mà xuất ra T bước thời gian (vd: T = 40 lát cắt dọc theo chiều ngang của dòng chữ). Tại mỗi bước t, mạng cho xác suất trên toàn bộ bảng chữ cái V (trong đó chỉ số 0 luôn là ký tự rỗng <blank>).
// Thuật toán CTC Greedy Decoder (2 quy tắc vàng):
// Ở mỗi bước t, chọn ký tự có xác suất cao nhất (argmax). Chuỗi thô có dạng: _ C C _ O O F F _ F _ E E _ E _ (dấu _ là <blank>).
// Quy tắc 1 (Gộp trùng liên tiếp): Các ký tự giống nhau đứng sát nhau chỉ giữ 1 (C C -> C). Nhờ có <blank> xen giữa, hai chữ giống nhau thật sự như F _ F hay E _ E vẫn tách biệt thành FF và EE!
// Quy tắc 2 (Xóa <blank>): Loại bỏ toàn bộ chỉ số 0 $\rightarrow$ thu được "COFFEE"

use image::imageops::{crop_imm, resize, FilterType};
use image::{GrayImage, Luma, Rgb, RgbImage};
use imageproc::contrast::{threshold, ThresholdType};
use imageproc::region_labelling::{connected_components, Connectivity};
use ndarray::Array4;
use ort::session::Session;
use std::collections::HashMap;
use std::error::Error;
use std::path::Path;
use std::time::Instant;

// =========================================================================
// PHẦN 1: BẢNG CHỮ CÁI (DICTIONARY) CHO CTC DECODER
// Quy ước chuẩn CTC: index 0 = <blank>, các ký tự thật bắt đầu từ index 1!
// =========================================================================
const CHARSET: &str = " 0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz:,.-";

#[derive(Debug, Clone)]
pub struct TextBox {
    pub x1: u32,
    pub y1: u32,
    pub x2: u32,
    pub y2: u32,
}

impl TextBox {
    pub fn width(&self) -> u32 {
        self.x2.saturating_sub(self.x1)
    }
    pub fn height(&self) -> u32 {
        self.y2.saturating_sub(self.y1)
    }
}

#[derive(Debug)]
pub struct OcrResult {
    pub bbox: TextBox,
    pub text: String,
    pub confidence: f32,
}

// =========================================================================
// PHẦN 2: GIAI ĐOẠN 1 - DBNET TEXT DETECTION (GIỮ NGUYÊN TỪ BƯỚC 1)
// =========================================================================
fn preprocess_dbnet(img: &RgbImage) -> Array4<f32> {
    let (w, h) = img.dimensions();
    let mean = [0.485f32, 0.456, 0.406];
    let std = [0.229f32, 0.224, 0.225];

    let mut tensor = Array4::<f32>::zeros((1, 3, h as usize, w as usize));
    for (x, y, p) in img.enumerate_pixels() {
        for c in 0..3 {
            tensor[[0, c, y as usize, x as usize]] = (p[c] as f32 / 255.0 - mean[c]) / std[c];
        }
    }
    tensor
}

fn run_dbnet_or_simulate(model_path: &str, img: &RgbImage) -> Result<GrayImage, Box<dyn Error>> {
    let (w, h) = img.dimensions();

    if Path::new(model_path).exists() {
        let env = ort::init().build()?;
        let mut session = Session::builder(&env)?.commit_from_file(model_path)?;
        let input_tensor = preprocess_dbnet(img);

        let shape = [1usize, 3, h as usize, w as usize];
        let slice = input_tensor.as_slice().ok_or("Tensor khong lien tuc")?;
        let input_val = ort::value::TensorRef::from_array_view((shape, slice))?;

        let outputs = session.run(ort::inputs!["x" => input_val])?;
        let (_shape, data) = outputs[0].try_extract_tensor::<f32>()?;

        let mut gray = GrayImage::new(w, h);
        for y in 0..h {
            for x in 0..w {
                let p = data[(y * w + x) as usize].clamp(0.0, 1.0);
                gray.put_pixel(x, y, Luma([(p * 255.0) as u8]));
            }
        }
        Ok(gray)
    } else {
        let mut prob_img = GrayImage::from_pixel(w, h, Luma([10]));
        let fake_text_regions = [
            (40u32, 30u32, 260u32, 58u32), // Dòng 1: "COFFEE HOUSE"
            (40, 95, 190, 120),            // Dòng 2 trái: "LATTE x2"
            (280, 95, 390, 120),           // Dòng 2 phải: "90,000d"
            (40, 160, 390, 190),           // Dòng 3: "TOTAL: 90,000d"
        ];
        for (x1, y1, x2, y2) in fake_text_regions {
            for y in y1..y2.min(h) {
                for x in x1..x2.min(w) {
                    prob_img.put_pixel(x, y, Luma([230]));
                }
            }
        }
        Ok(prob_img)
    }
}

fn extract_text_boxes(prob_map: &GrayImage, prob_thresh: u8, unclip_pad: u32) -> Vec<TextBox> {
    let (w, h) = prob_map.dimensions();
    let binary = threshold(prob_map, prob_thresh, ThresholdType::Binary);
    let labels = connected_components(&binary, Connectivity::Eight, Luma([0u8]));

    let mut bounds: HashMap<u32, (u32, u32, u32, u32)> = HashMap::new();
    for (x, y, Luma([label])) in labels.enumerate_pixels() {
        if *label == 0 {
            continue;
        }
        bounds
            .entry(*label)
            .and_modify(|b| {
                b.0 = b.0.min(x);
                b.1 = b.1.min(y);
                b.2 = b.2.max(x);
                b.3 = b.3.max(y);
            })
            .or_insert((x, y, x, y));
    }

    let mut boxes: Vec<TextBox> = bounds
        .into_values()
        .filter_map(|(x1, y1, x2, y2)| {
            if (x2 - x1) < 10 || (y2 - y1) < 10 {
                return None;
            }
            Some(TextBox {
                x1: x1.saturating_sub(unclip_pad),
                y1: y1.saturating_sub(unclip_pad),
                x2: (x2 + unclip_pad).min(w - 1),
                y2: (y2 + unclip_pad).min(h - 1),
            })
        })
        .collect();

    boxes.sort_by(|a, b| {
        if a.y1.abs_diff(b.y1) <= 15 {
            a.x1.cmp(&b.x1)
        } else {
            a.y1.cmp(&b.y1)
        }
    });
    boxes
}

// =========================================================================
// PHẦN 3: [M] GIAI ĐOẠN 2 - TIỀN XỬ LÝ ẢNH CẮT CHO CRNN / SVTR
// - Cắt vùng chữ theo `TextBox`
// - Resize giữ đúng tỷ lệ về chiều cao chuẩn `target_h = 48`
// - Đệm (pad) bên phải cho đủ chiều rộng `max_w = 320`
// - Chuẩn hóa về [-1.0, 1.0]: (pixel / 255.0 - 0.5) / 0.5 -> [1, 3, 48, 320]
// =========================================================================
fn preprocess_rec_crop(img: &RgbImage, bbox: &TextBox, target_h: u32, max_w: u32) -> Array4<f32> {
    let cropped = crop_imm(
        img,
        bbox.x1,
        bbox.y1,
        bbox.width().max(1),
        bbox.height().max(1),
    )
    .to_image();
    let (cw, ch) = cropped.dimensions();

    let ratio = cw as f32 / ch as f32;
    let new_w = ((target_h as f32 * ratio).round() as u32).clamp(1, max_w);
    let resized = resize(&cropped, new_w, target_h, FilterType::Triangle);

    let mut tensor = Array4::<f32>::zeros((1, 3, target_h as usize, max_w as usize));
    for (x, y, p) in resized.enumerate_pixels() {
        for c in 0..3 {
            tensor[[0, c, y as usize, x as usize]] = (p[c] as f32 / 255.0 - 0.5) / 0.5;
        }
    }
    tensor
}

// =========================================================================
// PHẦN 4: [M] THUẬT TOÁN CTC GREEDY DECODER THUẦN RUST
// Đầu vào:
//   - `probs`: mảng phẳng xác suất kích thước [timesteps * vocab_size]
//   - `timesteps`: số bước thời gian T (vd: 40)
//   - `vocab_size`: số lớp V = 1 (blank ở index 0) + CHARSET.len()
// Trả về: (chuỗi văn bản đã giải mã, độ tự tin trung bình)
// =========================================================================
fn ctc_greedy_decode(probs: &[f32], timesteps: usize, vocab_size: usize) -> (String, f32) {
    let chars: Vec<char> = CHARSET.chars().collect();
    let mut decoded = String::new();
    let mut conf_sum = 0.0f32;
    let mut conf_cnt = 0usize;
    let mut prev_idx: usize = 0; // Theo dõi chỉ số bước trước để gộp ký tự lặp

    for t in 0..timesteps {
        let row = &probs[t * vocab_size..(t + 1) * vocab_size];

        // 1. Tìm chỉ số có xác suất cao nhất (argmax) tại bước thời gian t
        let mut best_idx = 0usize;
        let mut best_prob = -1.0f32;
        for (idx, &p) in row.iter().enumerate() {
            if p > best_prob {
                best_prob = p;
                best_idx = idx;
            }
        }

        // 2. Quy tắc CTC:
        //    - Bỏ qua nếu là <blank> (index == 0)
        //    - Bỏ qua nếu trùng với ký tự ngay bước trước (gộp lặp: "CC" -> "C")
        if best_idx != 0 && best_idx != prev_idx {
            if let Some(&ch) = chars.get(best_idx - 1) {
                decoded.push(ch);
                conf_sum += best_prob;
                conf_cnt += 1;
            }
        }
        prev_idx = best_idx;
    }

    let avg_conf = if conf_cnt > 0 {
        conf_sum / conf_cnt as f32
    } else {
        0.0
    };
    (decoded, avg_conf)
}

// Hàm sinh chuỗi CTC thô mô phỏng (có lặp ký tự & <blank> xen giữa) để kiểm chứng CTC Decoder
// Ví dụ: "COFFEE" -> ['_', 'C', 'C', '_', 'O', 'F', '_', 'F', 'E', '_', 'E', '_']
fn simulate_ctc_probs(target_text: &str, vocab_size: usize) -> (Vec<f32>, usize, String) {
    let chars: Vec<char> = CHARSET.chars().collect();
    let mut seq_indices: Vec<usize> = vec![0]; // Bắt đầu bằng <blank>

    let mut prev_c = '\0';
    for ch in target_text.chars() {
        let idx = chars
            .iter()
            .position(|&c| c == ch)
            .map(|i| i + 1)
            .unwrap_or(0);
        // Nếu 2 ký tự liên tiếp giống nhau (vd: FF, EE, TT, 00), BẮT BUỘC chèn <blank> (0) ở giữa!
        if ch == prev_c {
            seq_indices.push(0);
        }
        // Cố tình lặp 2 bước thời gian liên tiếp để kiểm chứng CTC gộp lặp!
        seq_indices.push(idx);
        seq_indices.push(idx);
        prev_c = ch;
    }
    seq_indices.push(0);

    let timesteps = seq_indices.len();
    let mut probs = vec![0.001f32; timesteps * vocab_size];
    let mut raw_debug = String::new();

    for (t, &cls_idx) in seq_indices.iter().enumerate() {
        probs[t * vocab_size + cls_idx] = 0.96;
        if cls_idx == 0 {
            raw_debug.push('_');
        } else {
            raw_debug.push(chars[cls_idx - 1]);
        }
    }

    (probs, timesteps, raw_debug)
}

// =========================================================================
// PHẦN 5: [M] CHẠY RECOGNITION (CRNN/SVTR THẬT QUA `ort` HOẶC MÔ PHỎNG)
// =========================================================================
fn run_rec_or_simulate(
    rec_model_path: &str,
    img: &RgbImage,
    bbox: &TextBox,
    box_idx: usize,
) -> Result<(String, f32, Option<String>), Box<dyn Error>> {
    let target_h = 48u32;
    let max_w = 320u32;
    let vocab_size = CHARSET.len() + 1;

    // Luôn chạy bước tiền xử lý cắt & chuẩn hóa ảnh để đo đúng hiệu năng pipeline
    let input_tensor = preprocess_rec_crop(img, bbox, target_h, max_w);

    if Path::new(rec_model_path).exists() {
        let env = ort::init().build()?;
        let mut session = Session::builder(&env)?.commit_from_file(rec_model_path)?;

        let shape = [1usize, 3, target_h as usize, max_w as usize];
        let slice = input_tensor.as_slice().ok_or("Rec tensor khong lien tuc")?;
        let input_val = ort::value::TensorRef::from_array_view((shape, slice))?;

        let outputs = session.run(ort::inputs!["x" => input_val])?;
        let (out_shape, data) = outputs[0].try_extract_tensor::<f32>()?;
        let timesteps = out_shape[1] as usize;
        let out_vocab = out_shape[2] as usize;

        let (text, conf) = ctc_greedy_decode(data, timesteps, out_vocab);
        Ok((text, conf, None))
    } else {
        // Chế độ mô phỏng: 4 chuỗi tương ứng 4 vùng chữ trên hóa đơn
        let simulated_texts = ["COFFEE HOUSE", "LATTE x2", "90,000d", "TOTAL: 90,000d"];
        let expected = simulated_texts.get(box_idx).copied().unwrap_or("UNKNOWN");

        let (probs, timesteps, raw_ctc) = simulate_ctc_probs(expected, vocab_size);
        let (text, conf) = ctc_greedy_decode(&probs, timesteps, vocab_size);
        Ok((text, conf, Some(raw_ctc)))
    }
}

// =========================================================================
// PHẦN 6: CHẠY PIPELINE OCR 2 BƯỚC HOÀN CHỈNH & TÁI TẠO BỐ CỤC HÓA ĐƠN
// =========================================================================
fn main() -> Result<(), Box<dyn Error>> {
    let det_model = "dbnet_det.onnx";
    let rec_model = "crnn_rec.onnx";
    let receipt_img = RgbImage::from_pixel(448, 256, Rgb([245, 245, 245]));

    println!("================ OFFLINE-OCR-ENGINE (STEP 2: END-TO-END) ================");
    let t_total = Instant::now();

    // BƯỚC 1: TEXT DETECTION (DBNET)
    let prob_map = run_dbnet_or_simulate(det_model, &receipt_img)?;
    let boxes = extract_text_boxes(&prob_map, 76, 4);

    // BƯỚC 2: TEXT RECOGNITION (CRNN/SVTR + CTC GREEDY DECODING)
    let mut results: Vec<OcrResult> = Vec::with_capacity(boxes.len());
    for (idx, bbox) in boxes.iter().enumerate() {
        let (text, conf, raw_ctc) = run_rec_or_simulate(rec_model, &receipt_img, bbox, idx)?;
        if let Some(raw) = raw_ctc {
            println!("  Box #{} | CTC raw : {}", idx + 1, raw);
            println!(
                "         | Decoded : \"{}\" (conf = {:.1}%)",
                text,
                conf * 100.0
            );
        }
        results.push(OcrResult {
            bbox: bbox.clone(),
            text,
            confidence: conf,
        });
    }

    // BƯỚC 3: GHÉP VĂN BẢN THEO BỐ CỤC DÒNG (CÙNG Y -> CÁCH NHAU BẰNG TAB, KHÁC Y -> XUỐNG DÒNG)
    println!("-------------------------------------------------------------------------");
    println!("[VAN BAN TRICH XUAT TU HOA DON]");
    let mut last_y: Option<u32> = None;
    for res in &results {
        if let Some(py) = last_y {
            if res.bbox.y1.abs_diff(py) <= 15 {
                print!("\t\t{}", res.text);
            } else {
                println!();
                print!("  {}", res.text);
            }
        } else {
            print!("  {}", res.text);
        }
        last_y = Some(res.bbox.y1);
    }
    println!("\n-------------------------------------------------------------------------");
    println!(
        "Hoan tat toan bo pipeline 2 buoc (Det + Rec + CTC) trong {:.2} ms!",
        t_total.elapsed().as_secs_f64() * 1000.0
    );
    println!("=========================================================================");
    Ok(())
}

// 3. Chạy và kiểm chứng trên PowerShell
// cargo run --release

// Bạn sẽ thấy toàn bộ quá trình CTC Greedy Decoder rút gọn chuỗi thô _CCOOFF_FFEE_EE  HHOOUUSSEE_ thành "COFFEE HOUSE" chính xác từng ký tự kép (FF, EE) và ghép lại thành bố cục hóa đơn 3 dòng sạch sẽ.

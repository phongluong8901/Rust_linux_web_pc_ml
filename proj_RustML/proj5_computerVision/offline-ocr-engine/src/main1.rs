use image::{GrayImage, Luma, Rgb, RgbImage};
use imageproc::contrast::{threshold, ThresholdType};
use imageproc::drawing::draw_hollow_rect_mut;
use imageproc::rect::Rect;
use imageproc::region_labelling::{connected_components, Connectivity};
use ndarray::Array4;
use ort::session::Session;
use std::collections::HashMap;
use std::error::Error;
use std::path::Path;
use std::time::Instant;

// =========================================================================
// PHẦN 1: CẤU TRÚC KHUNG CHỮ (TEXT BOX)
// =========================================================================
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

// =========================================================================
// PHẦN 2: TIỀN XỬ LÝ ẢNH CHO DBNET (CHUẨN HÓA IMAGENET -> NCHW [1, 3, H, W])
// DBNet yêu cầu chiều dài & rộng chia hết cho 32 và chuẩn hóa theo mean/std ImageNet:
//   mean = [0.485, 0.456, 0.406], std = [0.229, 0.224, 0.225]
// =========================================================================
fn preprocess_dbnet(img: &RgbImage) -> Array4<f32> {
    let (w, h) = img.dimensions();
    let mean = [0.485f32, 0.456, 0.406];
    let std = [0.229f32, 0.224, 0.225];

    let mut tensor = Array4::<f32>::zeros((1, 3, h as usize, w as usize));
    for (x, y, p) in img.enumerate_pixels() {
        for c in 0..3 {
            let val = (p[c] as f32 / 255.0 - mean[c]) / std[c];
            tensor[[0, c, y as usize, x as usize]] = val;
        }
    }
    tensor
}

// =========================================================================
// PHẦN 3: CHẠY DBNET THẬT QUA `ort` HOẶC SINH PROBABILITY MAP MÔ PHỎNG
// Đầu ra luôn là `GrayImage` (0..255) biểu diễn xác suất pixel thuộc vùng chữ.
// =========================================================================
fn run_dbnet_or_simulate(model_path: &str, img: &RgbImage) -> Result<GrayImage, Box<dyn Error>> {
    let (w, h) = img.dimensions();

    if Path::new(model_path).exists() {
        // CHẾ ĐỘ CHẠY THẬT: Nạp `det.onnx` (DBNet / PP-OCRv4 Det)
        let env = ort::init().build()?;

        let mut session = Session::builder(&env)?.commit_from_file(model_path)?;
        let input_tensor = preprocess_dbnet(img);

        // Truyền trực tiếp tuple (shape, &[f32]) để tránh xung đột phiên bản ndarray
        let shape = [1usize, 3, h as usize, w as usize];
        let slice = input_tensor
            .as_slice()
            .ok_or("Tensor khong lien tuc trong RAM")?;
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
        // CHẾ ĐỘ MÔ PHỎNG OFFLINE: Tạo bản đồ xác suất của 1 hóa đơn gồm 4 vùng chữ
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

// =========================================================================
// PHẦN 4: HẬU XỬ LÝ DBNET BẰNG `imageproc`
// 1. Nhị phân hóa (Threshold): giữ pixel có xác suất > 0.3 (~76/255)
// 2. Connected Components (8 hướng): gom các pixel liền kề thành từng vùng ID riêng
// 3. Tính Bounding Box + Nới khung (Unclip) + Lọc bỏ nhiễu quá nhỏ
// 4. Sắp xếp theo thứ tự đọc tự nhiên (trên xuống dưới, trái sang phải)
// =========================================================================
fn extract_text_boxes(prob_map: &GrayImage, prob_thresh: u8, unclip_pad: u32) -> Vec<TextBox> {
    let (w, h) = prob_map.dimensions();

    // 1. Nhị phân hóa bản đồ xác suất: pixel > prob_thresh -> 255, ngược lại -> 0
    let binary = threshold(prob_map, prob_thresh, ThresholdType::Binary);

    // 2. Gán nhãn vùng liên thông (Connected Components): mỗi khối chữ nhận 1 ID > 0
    let labels = connected_components(&binary, Connectivity::Eight, Luma([0u8]));

    // 3. Gom tọa độ (min_x, min_y, max_x, max_y) cho từng vùng liên thông
    let mut bounds: HashMap<u32, (u32, u32, u32, u32)> = HashMap::new();
    for (x, y, Luma([label])) in labels.enumerate_pixels() {
        if *label == 0 {
            continue; // Bỏ qua nền đen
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

    // 4. Lọc nhiễu (< 10x10 px) và nới rộng khung (Unclip) để không cắt mất nét chữ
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

    // 5. Sắp xếp thứ tự đọc: nếu 2 khung lệch chiều dọc <= 15px thì coi là CÙNG 1 DÒNG -> xếp theo x1
    boxes.sort_by(|a, b| {
        if a.y1.abs_diff(b.y1) <= 15 {
            a.x1.cmp(&b.x1)
        } else {
            a.y1.cmp(&b.y1)
        }
    });

    boxes
}

fn main() -> Result<(), Box<dyn Error>> {
    let det_model = "dbnet_det.onnx";
    let (img_w, img_h) = (448u32, 256u32); // Kích thước chia hết cho 32 chuẩn DBNet

    println!("================ OFFLINE-OCR-ENGINE (STEP 1: TEXT DETECTION) ================");

    // 1. Tạo ảnh hóa đơn nền trắng giả lập (448 x 256)
    let mut receipt_img = RgbImage::from_pixel(img_w, img_h, Rgb([245, 245, 245]));

    let t0 = Instant::now();
    // 2. Chạy DBNet (hoặc mô phỏng) lấy bản đồ xác suất
    let prob_map = run_dbnet_or_simulate(det_model, &receipt_img)?;

    // 3. Trích xuất khung chữ bằng imageproc (ngưỡng 0.3 = 76/255, nới khung 4px)
    let text_boxes = extract_text_boxes(&prob_map, 76, 4);
    let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;

    println!(
        "[DBNET DET] Phat hien {} vung chu trong {:.2} ms (da sap xep thu tu doc):",
        text_boxes.len(),
        elapsed_ms
    );
    println!("-----------------------------------------------------------------------------");

    for (idx, b) in text_boxes.iter().enumerate() {
        println!(
            "  Box #{:<2} | ({:>3}, {:>3}) -> ({:>3}, {:>3}) | size = {:>3}x{:<3}",
            idx + 1,
            b.x1,
            b.y1,
            b.x2,
            b.y2,
            b.width(),
            b.height()
        );

        // Vẽ khung chữ màu xanh lá lên ảnh hóa đơn để kiểm chứng trực quan
        let rect = Rect::at(b.x1 as i32, b.y1 as i32).of_size(b.width(), b.height());
        draw_hollow_rect_mut(&mut receipt_img, rect, Rgb([0, 180, 0]));
    }

    receipt_img.save("detected_boxes.png")?;
    println!("-----------------------------------------------------------------------------");
    println!("[SAVED] Da luu anh kiem chung khung chu -> 'detected_boxes.png'");
    println!("=============================================================================");
    Ok(())
}

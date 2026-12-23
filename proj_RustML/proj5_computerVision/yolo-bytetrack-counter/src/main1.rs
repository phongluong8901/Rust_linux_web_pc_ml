use image::{imageops::FilterType, DynamicImage, GenericImageView, Rgb, RgbImage};
use ndarray::Array4;
use ort::session::Session;
use std::error::Error;
use std::path::Path;
use std::time::Instant;

// =========================================================================
// PHẦN 1: CẤU TRÚC KHUNG HÌNH (BOUNDING BOX) & TÍNH IOU
// =========================================================================
#[derive(Debug, Clone)]
pub struct Detection {
    pub x1: f32,         // Góc trên-trái X (theo tọa độ ảnh gốc)
    pub y1: f32,         // Góc trên-trái Y
    pub x2: f32,         // Góc dưới-phải X
    pub y2: f32,         // Góc dưới-phải Y
    pub score: f32,      // Độ tự tin (0.0 .. 1.0)
    pub class_id: usize, // Lớp COCO (0 = person, 2 = car, 3 = motorcycle, 5 = bus, 7 = truck)
}

impl Detection {
    pub fn area(&self) -> f32 {
        (self.x2 - self.x1).max(0.0) * (self.y2 - self.y1).max(0.0)
    }

    // Tính IoU (Intersection over Union) giữa 2 khung hình — dùng cho cả NMS lẫn ByteTrack!
    pub fn iou(&self, other: &Detection) -> f32 {
        let inter_x1 = self.x1.max(other.x1);
        let inter_y1 = self.y1.max(other.y1);
        let inter_x2 = self.x2.min(other.x2);
        let inter_y2 = self.y2.min(other.y2);

        let inter_area = (inter_x2 - inter_x1).max(0.0) * (inter_y2 - inter_y1).max(0.0);
        let union_area = self.area() + other.area() - inter_area;
        if union_area <= 1e-6 {
            0.0
        } else {
            inter_area / union_area
        }
    }
}

// =========================================================================
// PHẦN 2: TIỀN XỬ LÝ LETTERBOX (GIỮ TỶ LỆ ẢNH -> [1, 3, 640, 640] NCHW)
// Trả về: (Tensor đầu vào, tỷ lệ scale, phần đệm pad_x, pad_y)
// để sau khi YOLO đoán xong ta quy đổi tọa độ ngược về đúng ảnh gốc!
// =========================================================================
struct LetterboxResult {
    tensor: Array4<f32>,
    scale: f32,
    pad_x: f32,
    pad_y: f32,
}

fn preprocess_letterbox(img: &DynamicImage, target_size: u32) -> LetterboxResult {
    let (orig_w, orig_h) = img.dimensions();

    // 1. Tính tỷ lệ thu phóng nhỏ nhất để ảnh nằm gọn trong ô vuông 640x640 không bị méo
    let scale = (target_size as f32 / orig_w as f32).min(target_size as f32 / orig_h as f32);
    let new_w = (orig_w as f32 * scale).round() as u32;
    let new_h = (orig_h as f32 * scale).round() as u32;

    let pad_x = (target_size - new_w) / 2;
    let pad_y = (target_size - new_h) / 2;

    // 2. Resize ảnh gốc và dán vào giữa nền xám (114, 114, 114) chuẩn YOLOv8
    let resized = img
        .resize_exact(new_w, new_h, FilterType::Triangle)
        .to_rgb8();
    let mut canvas = RgbImage::from_pixel(target_size, target_size, Rgb([114, 114, 114]));
    image::imageops::overlay(&mut canvas, &resized, pad_x as i64, pad_y as i64);

    // 3. Chuyển đổi sang Tensor 4D [1, 3, H, W] (NCHW) và chuẩn hóa pixel từ 0..255 -> 0.0..1.0
    let mut tensor = Array4::<f32>::zeros((1, 3, target_size as usize, target_size as usize));
    for (x, y, pixel) in canvas.enumerate_pixels() {
        let (r, g, b) = (pixel[0], pixel[1], pixel[2]);
        tensor[[0, 0, y as usize, x as usize]] = r as f32 / 255.0;
        tensor[[0, 1, y as usize, x as usize]] = g as f32 / 255.0;
        tensor[[0, 2, y as usize, x as usize]] = b as f32 / 255.0;
    }

    LetterboxResult {
        tensor,
        scale,
        pad_x: pad_x as f32,
        pad_y: pad_y as f32,
    }
}

// =========================================================================
// PHẦN 3: THUẬT TOÁN NMS (NON-MAXIMUM SUPPRESSION) THUẦN RUST
// Loại bỏ các khung hình dự đoán trùng lặp trên cùng 1 vật thể:
//   1. Sắp xếp toàn bộ khung theo `score` giảm dần.
//   2. Chọn khung điểm cao nhất đưa vào kết quả.
//   3. Loại bỏ mọi khung cùng lớp có `IoU > iou_thresh` với khung vừa chọn.
// =========================================================================
fn non_max_suppression(mut dets: Vec<Detection>, iou_thresh: f32) -> Vec<Detection> {
    dets.sort_unstable_by(|a, b| b.score.total_cmp(&a.score));

    let mut kept: Vec<Detection> = Vec::new();
    let mut suppressed = vec![false; dets.len()];

    for i in 0..dets.len() {
        if suppressed[i] {
            continue;
        }
        let current = &dets[i];
        kept.push(current.clone());

        for j in (i + 1)..dets.len() {
            if suppressed[j] {
                continue;
            }
            if dets[j].class_id == current.class_id && current.iou(&dets[j]) > iou_thresh {
                suppressed[j] = true;
            }
        }
    }
    kept
}

// =========================================================================
// PHẦN 4: CHẠY SUY LUẬN YOLOV8 BẰNG `ort` (HỖ TRỢ CHẠY THẬT HOẶC MÔ PHỎNG)
// =========================================================================
fn run_yolov8_onnx(
    model_path: &str,
    prep: &LetterboxResult,
    conf_thresh: f32,
) -> Result<Vec<Detection>, Box<dyn Error>> {
    // 1. Nạp file mô hình `yolov8n.onnx` vào ONNX Runtime Session
    let session = Session::builder()?.commit_from_file(model_path)?;

    // 2. Chạy suy luận (Forward Pass)
    let outputs = session.run(ort::inputs!["images" => prep.tensor.view()]?)?;
    // Đầu ra chuẩn của YOLOv8 có shape [1, 84, 8400]
    let output = outputs[0].try_extract_tensor::<f32>()?;
    let view = output.view();
    let num_boxes = view.shape()[2]; // 8400 ô dự đoán
    let num_attrs = view.shape()[1]; // 4 tọa độ + 80 lớp = 84

    let mut raw_dets = Vec::new();
    for b in 0..num_boxes {
        // Tìm lớp có xác suất cao nhất trong 80 lớp COCO (chỉ số 4..84)
        let mut best_cls = 0usize;
        let mut best_score = 0.0f32;
        for c in 4..num_attrs {
            let s = view[[0, c, b]];
            if s > best_score {
                best_score = s;
                best_cls = c - 4;
            }
        }

        if best_score < conf_thresh {
            continue;
        }

        // Quy đổi (cx, cy, w, h) trên ảnh 640x640 ngược về (x1, y1, x2, y2) trên ảnh gốc
        let cx = (view[[0, 0, b]] - prep.pad_x) / prep.scale;
        let cy = (view[[0, 1, b]] - prep.pad_y) / prep.scale;
        let w = view[[0, 2, b]] / prep.scale;
        let h = view[[0, 3, b]] / prep.scale;

        raw_dets.push(Detection {
            x1: cx - w * 0.5,
            y1: cy - h * 0.5,
            x2: cx + w * 0.5,
            y2: cy + h * 0.5,
            score: best_score,
            class_id: best_cls,
        });
    }

    Ok(raw_dets)
}

fn main() -> Result<(), Box<dyn Error>> {
    let model_path = "yolov8n.onnx";
    let conf_thresh = 0.25;
    let iou_thresh = 0.45;

    println!("================ YOLO-BYTETRACK-COUNTER (STEP 1) ================");

    // 1. Tạo 1 ảnh màu giả lập độ phân giải HD (1280 x 720) để test tiền xử lý Letterbox
    let dummy_frame = DynamicImage::ImageRgb8(RgbImage::from_pixel(1280, 720, Rgb([40, 45, 50])));
    let t_pre = Instant::now();
    let prep = preprocess_letterbox(&dummy_frame, 640);
    println!(
        "[PREPROCESS] 1280x720 -> {:?} | scale={:.3}, pad=({:.0}, {:.0}) | {:.2} ms",
        prep.tensor.shape(),
        prep.scale,
        prep.pad_x,
        prep.pad_y,
        t_pre.elapsed().as_secs_f64() * 1000.0
    );

    // 2. Chạy suy luận thật nếu có `yolov8n.onnx`, nếu chưa có thì sinh box trùng lặp để test NMS
    let raw_dets = if Path::new(model_path).exists() {
        println!("[INFERENCE] Dang chay YOLOv8 that tu '{model_path}'...");
        let t_inf = Instant::now();
        let dets = run_yolov8_onnx(model_path, &prep, conf_thresh)?;
        println!(
            "[INFERENCE] Hoan tat trong {:.2} ms | Raw boxes: {}",
            t_inf.elapsed().as_secs_f64() * 1000.0,
            dets.len()
        );
        dets
    } else {
        println!("[INFO] Chua thay '{model_path}' -> chay che do mo phong de kiem chung NMS!");
        // 5 khung thô (trong đó 3 khung đoán trùng 1 người, 2 khung đoán trùng 1 ô tô)
        vec![
            Detection {
                x1: 100.0,
                y1: 200.0,
                x2: 180.0,
                y2: 380.0,
                score: 0.91,
                class_id: 0,
            },
            Detection {
                x1: 104.0,
                y1: 205.0,
                x2: 182.0,
                y2: 378.0,
                score: 0.84,
                class_id: 0,
            }, // Trùng người 1
            Detection {
                x1: 98.0,
                y1: 196.0,
                x2: 176.0,
                y2: 375.0,
                score: 0.72,
                class_id: 0,
            }, // Trùng người 1
            Detection {
                x1: 420.0,
                y1: 300.0,
                x2: 610.0,
                y2: 430.0,
                score: 0.88,
                class_id: 2,
            },
            Detection {
                x1: 428.0,
                y1: 305.0,
                x2: 615.0,
                y2: 426.0,
                score: 0.65,
                class_id: 2,
            }, // Trùng xe 1
        ]
    };

    // 3. Chạy NMS lọc khung trùng lặp
    let t_nms = Instant::now();
    let final_dets = non_max_suppression(raw_dets.clone(), iou_thresh);
    println!(
        "[NMS] {} khung tho -> con {} vat the duy nhat (IoU={iou_thresh}) | {:.3} ms",
        raw_dets.len(),
        final_dets.len(),
        t_nms.elapsed().as_secs_f64() * 1000.0
    );
    println!("-----------------------------------------------------------------");
    for (idx, d) in final_dets.iter().enumerate() {
        let label = match d.class_id {
            0 => "person",
            2 => "car",
            3 => "motorcycle",
            5 => "bus",
            7 => "truck",
            _ => "object",
        };
        println!(
            "  #{:<2} {:<10} | conf={:.2} | box=({:.1}, {:.1}, {:.1}, {:.1})",
            idx + 1,
            label,
            d.score,
            d.x1,
            d.y1,
            d.x2,
            d.y2
        );
    }
    println!("=================================================================");
    Ok(())
}

// 4. Chạy và kiểm chứng trên PowerShell
// cargo run --release

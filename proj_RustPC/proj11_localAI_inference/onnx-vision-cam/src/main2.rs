// Sang Bước 3 của onnx-vision-cam: tích hợp ort (ONNX Runtime) để nạp trực tiếp mô hình yolov8n.onnx chạy offline trên CPU,
// thực hiện suy luận trên tensor [1, 3, 640, 640] từ ảnh đầu vào, lọc NMS và vẽ Bounding Box trực tiếp ra detected.jpg.

use image::imageops::FilterType;
use image::{GenericImageView, Rgb, RgbImage}; // [M] Thêm Rgb và RgbImage để vẽ khung Bounding Box lên ảnh
use ort::session::Session; // Phiên chạy mô hình ONNX Runtime
use ort::value::Tensor; // Đóng gói dữ liệu tensor đầu vào cho mô hình ONNX
use std::env;
use std::error::Error;
use std::path::Path;
use std::time::Instant;

const MODEL_SIZE: u32 = 640; // Kích thước chuẩn đầu vào của YOLOv8 (640x640)
const CONF_THRESHOLD: f32 = 0.45; // Ngưỡng độ tin cậy tối thiểu để giữ lại vật thể
const IOU_THRESHOLD: f32 = 0.45; // Ngưỡng chồng lấn IoU dùng trong thuật toán NMS
const BOX_THICKNESS: u32 = 3; // [M] Độ dày nét vẽ khung Bounding Box (pixel)

// [M] Bảng màu rực rỡ phân biệt từng lớp vật thể khi vẽ khung
const BOX_PALETTE: [Rgb<u8>; 6] = [
    Rgb([0, 220, 100]),  // Xanh lá sáng
    Rgb([255, 70, 70]),  // Đỏ tươi
    Rgb([40, 165, 255]), // Xanh dương
    Rgb([255, 195, 0]),  // Vàng cam
    Rgb([195, 85, 255]), // Tím
    Rgb([0, 225, 225]),  // Xanh ngọc
];

// 80 nhãn vật thể chuẩn bộ dữ liệu COCO dùng trong YOLOv8
const COCO_CLASSES: [&str; 80] = [
    "person",
    "bicycle",
    "car",
    "motorcycle",
    "airplane",
    "bus",
    "train",
    "truck",
    "boat",
    "traffic light",
    "fire hydrant",
    "stop sign",
    "parking meter",
    "bench",
    "bird",
    "cat",
    "dog",
    "horse",
    "sheep",
    "cow",
    "elephant",
    "bear",
    "zebra",
    "giraffe",
    "backpack",
    "umbrella",
    "handbag",
    "tie",
    "suitcase",
    "frisbee",
    "skis",
    "snowboard",
    "sports ball",
    "kite",
    "baseball bat",
    "baseball glove",
    "skateboard",
    "surfboard",
    "tennis racket",
    "bottle",
    "wine glass",
    "cup",
    "fork",
    "knife",
    "spoon",
    "bowl",
    "banana",
    "apple",
    "sandwich",
    "orange",
    "broccoli",
    "carrot",
    "hot dog",
    "pizza",
    "donut",
    "cake",
    "chair",
    "couch",
    "potted plant",
    "bed",
    "dining table",
    "toilet",
    "tv",
    "laptop",
    "mouse",
    "remote",
    "keyboard",
    "cell phone",
    "microwave",
    "oven",
    "toaster",
    "sink",
    "refrigerator",
    "book",
    "clock",
    "vase",
    "scissors",
    "teddy bear",
    "hair drier",
    "toothbrush",
];

// Lưu thông tin 1 vật thể sau khi quy đổi Bounding Box về kích thước ảnh gốc
#[derive(Clone, Debug)]
struct Detection {
    x1: f32,
    y1: f32,
    x2: f32,
    y2: f32,
    class_id: usize,
    score: f32,
}

// Tự động tìm và trỏ ORT_DYLIB_PATH tới file onnxruntime.dll đặt cùng thư mục .exe hoặc thư mục dự án
fn setup_onnxruntime_dylib() -> Result<(), Box<dyn Error>> {
    if env::var("ORT_DYLIB_PATH").is_err() {
        let mut dll_path = env::current_exe()?;
        dll_path.pop();
        dll_path.push("onnxruntime.dll");
        if dll_path.exists() {
            unsafe {
                env::set_var("ORT_DYLIB_PATH", dll_path);
            }
        } else if Path::new("onnxruntime.dll").exists() {
            unsafe {
                env::set_var("ORT_DYLIB_PATH", "onnxruntime.dll");
            }
        }
    }
    Ok(())
}

// Tính tỷ lệ diện tích giao trên hợp (Intersection over Union) giữa 2 khung chữ nhật
fn compute_iou(a: &Detection, b: &Detection) -> f32 {
    let inter_x1 = a.x1.max(b.x1);
    let inter_y1 = a.y1.max(b.y1);
    let inter_x2 = a.x2.min(b.x2);
    let inter_y2 = a.y2.min(b.y2);

    let inter_area = (inter_x2 - inter_x1).max(0.0) * (inter_y2 - inter_y1).max(0.0);
    let area_a = (a.x2 - a.x1).max(0.0) * (a.y2 - a.y1).max(0.0);
    let area_b = (b.x2 - b.x1).max(0.0) * (b.y2 - b.y1).max(0.0);
    let union_area = area_a + area_b - inter_area;

    if union_area > 0.0 {
        inter_area / union_area
    } else {
        0.0
    }
}

// Non-Maximum Suppression: giữ khung có score cao nhất, loại các khung trùng lặp cùng lớp
fn apply_nms(mut detections: Vec<Detection>, iou_thresh: f32) -> Vec<Detection> {
    detections.sort_by(|a, b| b.score.total_cmp(&a.score));
    let mut kept: Vec<Detection> = Vec::new();

    for cand in detections {
        let suppressed = kept
            .iter()
            .any(|k| k.class_id == cand.class_id && compute_iou(k, &cand) > iou_thresh);
        if !suppressed {
            kept.push(cand);
        }
    }
    kept
}

// [M] Vẽ đoạn thẳng dày `thickness` pixel lên ảnh RGB (hỗ trợ cả nét ngang và nét dọc)
fn draw_thick_line(
    canvas: &mut RgbImage,
    x_start: u32,
    y_start: u32,
    x_end: u32,
    y_end: u32,
    thickness: u32,
    color: Rgb<u8>,
) {
    let (w, h) = canvas.dimensions();
    if w == 0 || h == 0 {
        return;
    }
    let sx = x_start.min(x_end).min(w - 1);
    let ex = x_start.max(x_end).min(w - 1);
    let sy = y_start.min(y_end).min(h - 1);
    let ey = y_start.max(y_end).min(h - 1);

    for dy in 0..thickness {
        for dx in 0..thickness {
            let py0 = (sy + dy).min(h - 1);
            let py1 = (ey + dy).min(h - 1);
            let px0 = (sx + dx).min(w - 1);
            let px1 = (ex + dx).min(w - 1);

            for x in px0..=px1 {
                canvas.put_pixel(x, py0, color);
                canvas.put_pixel(x, py1, color);
            }
            for y in py0..=py1 {
                canvas.put_pixel(px0, y, color);
                canvas.put_pixel(px1, y, color);
            }
        }
    }
}

// [M] Vẽ toàn bộ Bounding Box và thanh nhãn màu ở góc trên bên trái mỗi khung lên ảnh gốc
fn render_detections_image(base_img: &RgbImage, detections: &[Detection]) -> RgbImage {
    let mut canvas = base_img.clone();
    let (img_w, img_h) = canvas.dimensions();
    if img_w == 0 || img_h == 0 {
        return canvas;
    }

    for d in detections {
        let x1 = (d.x1.max(0.0) as u32).min(img_w - 1);
        let y1 = (d.y1.max(0.0) as u32).min(img_h - 1);
        let x2 = (d.x2.max(0.0) as u32).min(img_w - 1);
        let y2 = (d.y2.max(0.0) as u32).min(img_h - 1);

        if x2 <= x1 || y2 <= y1 {
            continue;
        }

        let color = BOX_PALETTE[d.class_id % BOX_PALETTE.len()];

        // 1. Vẽ 4 cạnh khung chữ nhật Bounding Box
        draw_thick_line(&mut canvas, x1, y1, x2, y1, BOX_THICKNESS, color);
        draw_thick_line(&mut canvas, x1, y2, x2, y2, BOX_THICKNESS, color);
        draw_thick_line(&mut canvas, x1, y1, x1, y2, BOX_THICKNESS, color);
        draw_thick_line(&mut canvas, x2, y1, x2, y2, BOX_THICKNESS, color);

        // 2. Vẽ thanh nhãn màu nổi bật ở mép trên khung (độ rộng tỉ lệ theo độ tin cậy)
        let label_h = 12_u32.min(y2 - y1);
        let bar_top = y1.saturating_sub(label_h);
        let conf_ratio = d.score.clamp(0.1, 1.0);
        let box_w = x2 - x1;
        let bar_w = ((box_w as f32 * conf_ratio) as u32).clamp(24, box_w.max(24));
        let bar_right = (x1 + bar_w).min(img_w);

        for y in bar_top..(bar_top + label_h).min(img_h) {
            for x in x1..bar_right {
                canvas.put_pixel(x, y, color);
            }
        }
    }

    canvas
}

fn main() -> Result<(), Box<dyn Error>> {
    setup_onnxruntime_dylib()?;

    // Cú pháp: cargo run --release -- [duong_dan_anh] [duong_dan_model.onnx] [anh_xuat.jpg]
    let img_path = env::args()
        .nth(1)
        .unwrap_or_else(|| "sample.jpg".to_string());
    let model_path = env::args()
        .nth(2)
        .unwrap_or_else(|| "yolov8n.onnx".to_string());
    let out_path = env::args()
        .nth(3)
        .unwrap_or_else(|| "detected.jpg".to_string()); // [M] Đường dẫn file ảnh đầu ra có Bounding Box

    // 1. Nạp mô hình YOLOv8n vào ONNX Runtime
    let t_load = Instant::now();
    let session = Session::builder()?
        .commit_from_file(&model_path)
        .map_err(|e| format!("Khong nap duoc model '{model_path}': {e}"))?;
    println!(
        "[MODEL] Da nap '{model_path}' trong {:.1} ms",
        t_load.elapsed().as_secs_f64() * 1000.0
    );

    // 2. Mở ảnh gốc và tiền xử lý thành tensor NCHW [1, 3, 640, 640] chuẩn hóa [0.0..1.0]
    let t_pre = Instant::now();
    let img = image::open(&img_path).map_err(|e| format!("Khong mo duoc anh '{img_path}': {e}"))?;
    let (orig_w, orig_h) = img.dimensions();
    let rgb_orig = img.to_rgb8(); // [M] Giữ bản ảnh RGB gốc để vẽ Bounding Box chất lượng cao

    let resized = img
        .resize_exact(MODEL_SIZE, MODEL_SIZE, FilterType::Triangle)
        .to_rgb8();

    let pixel_count = (MODEL_SIZE * MODEL_SIZE) as usize;
    let mut tensor_nchw = vec![0.0_f32; 3 * pixel_count];

    for (x, y, rgb) in resized.enumerate_pixels() {
        let idx = (y * MODEL_SIZE + x) as usize;
        tensor_nchw[idx] = (rgb[0] as f32) / 255.0;
        tensor_nchw[pixel_count + idx] = (rgb[1] as f32) / 255.0;
        tensor_nchw[2 * pixel_count + idx] = (rgb[2] as f32) / 255.0;
    }
    let pre_ms = t_pre.elapsed().as_secs_f64() * 1000.0;

    // 3. Chạy suy luận trực tiếp trên CPU bằng ONNX Runtime
    let t_infer = Instant::now();
    let input_tensor = Tensor::from_array((
        [1_usize, 3, MODEL_SIZE as usize, MODEL_SIZE as usize],
        tensor_nchw,
    ))?;
    let outputs = session.run(ort::inputs![input_tensor]?)?;
    let (out_shape, out_data) = outputs[0].try_extract_raw_tensor::<f32>()?;
    let infer_ms = t_infer.elapsed().as_secs_f64() * 1000.0;

    // 4. Giải mã tensor đầu ra YOLOv8 dạng [1, 84, 8400]
    let num_boxes = out_shape[2] as usize;
    let scale_x = orig_w as f32 / MODEL_SIZE as f32;
    let scale_y = orig_h as f32 / MODEL_SIZE as f32;
    let mut raw_detections = Vec::new();

    for i in 0..num_boxes {
        let mut best_class = 0_usize;
        let mut best_score = 0.0_f32;

        for c in 0..80 {
            let score = out_data[(4 + c) * num_boxes + i];
            if score > best_score {
                best_score = score;
                best_class = c;
            }
        }

        if best_score < CONF_THRESHOLD {
            continue;
        }

        let cx = out_data[i];
        let cy = out_data[num_boxes + i];
        let w = out_data[2 * num_boxes + i];
        let h = out_data[3 * num_boxes + i];

        raw_detections.push(Detection {
            x1: ((cx - w * 0.5) * scale_x).clamp(0.0, orig_w as f32),
            y1: ((cy - h * 0.5) * scale_y).clamp(0.0, orig_h as f32),
            x2: ((cx + w * 0.5) * scale_x).clamp(0.0, orig_w as f32),
            y2: ((cy + h * 0.5) * scale_y).clamp(0.0, orig_h as f32),
            class_id: best_class,
            score: best_score,
        });
    }

    // 5. Lọc trùng khung bằng NMS, in kết quả và lưu ảnh Bounding Box ra `detected.jpg`
    let final_dets = apply_nms(raw_detections, IOU_THRESHOLD);

    println!(
        "[INFER] Anh: {img_path} ({orig_w}x{orig_h}) | Preprocess: {pre_ms:.1} ms | Inference: {infer_ms:.1} ms"
    );
    println!("[RESULT] Phat hien {} vat the:\n", final_dets.len());

    for (idx, d) in final_dets.iter().enumerate() {
        let label = COCO_CLASSES.get(d.class_id).copied().unwrap_or("unknown");
        println!(
            "  {}. {:<12} | Do tin cay: {:>5.1}% | Box: [{:.0}, {:.0}, {:.0}, {:.0}]",
            idx + 1,
            label,
            d.score * 100.0,
            d.x1,
            d.y1,
            d.x2,
            d.y2
        );
    }

    let annotated = render_detections_image(&rgb_orig, &final_dets); // [M]
    annotated.save(&out_path)?; // [M]
    println!("\n[OK] Da luu anh ket qua kem Bounding Box -> {out_path}");

    Ok(())
}

// Chạy và mở ảnh kết quả
// cargo run --release -- sample.jpg yolov8n.onnx detected.jpg
// Invoke-Item detected.jpg

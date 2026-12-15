use image::imageops::FilterType; // Thuật toán nội suy khi thu phóng ảnh (Triangle nhanh, chất lượng tốt)
use image::GenericImageView; // Trait lấy kích thước (width, height) của ảnh gốc
use std::env; // Đọc đường dẫn file ảnh truyền từ dòng lệnh
use std::error::Error; // Kiểu lỗi tổng quát cho hàm main
use std::time::Instant; // Đo thời gian nạp và tiền xử lý ảnh

const MODEL_SIZE: u32 = 640; // Kích thước chuẩn đầu vào của YOLOv8 (640x640 pixel)

fn main() -> Result<(), Box<dyn Error>> {
    // 1. Lấy đường dẫn ảnh từ tham số dòng lệnh (mặc định là "sample.jpg")
    let img_path = env::args()
        .nth(1)
        .unwrap_or_else(|| "sample.jpg".to_string());
    let started = Instant::now(); // Bấm giờ toàn bộ bước tiền xử lý

    // 2. Mở file ảnh từ ổ đĩa và giải mã sang định dạng RGB8 (3 kênh màu 0..255)
    let img = image::open(&img_path).map_err(|e| format!("Khong mo duoc anh '{img_path}': {e}"))?;
    let (orig_w, orig_h) = img.dimensions(); // Lưu kích thước gốc để sau này quy đổi tọa độ Bounding Box

    // 3. Resize ảnh về đúng 640x640 (khớp kích thước tensor đầu vào của YOLOv8n)
    let resized = img
        .resize_exact(MODEL_SIZE, MODEL_SIZE, FilterType::Triangle)
        .to_rgb8();

    // 4. Mô phỏng bước chuyển đổi HWC (Height x Width x Channel) -> NCHW [1, 3, 640, 640] và chuẩn hóa [0.0..1.0]
    let pixel_count = (MODEL_SIZE * MODEL_SIZE) as usize;
    let mut tensor_nchw = vec![0.0_f32; 3 * pixel_count]; // Bộ đệm tensor phẳng 3 kênh R, G, B nối tiếp nhau

    for (x, y, rgb) in resized.enumerate_pixels() {
        let idx = (y * MODEL_SIZE + x) as usize; // Vị trí điểm ảnh trong từng mặt phẳng kênh màu
        tensor_nchw[idx] = (rgb[0] as f32) / 255.0; // Kênh R (0..pixel_count)
        tensor_nchw[pixel_count + idx] = (rgb[1] as f32) / 255.0; // Kênh G (pixel_count..2*pixel_count)
        tensor_nchw[2 * pixel_count + idx] = (rgb[2] as f32) / 255.0; // Kênh B (2*pixel_count..3*pixel_count)
    }

    // 5. Lưu ảnh đã resize để kiểm tra trực quan
    let out_path = "preprocessed_640x640.jpg";
    resized.save(out_path)?;

    println!("[PREPROCESS] Anh goc      : {img_path} ({orig_w}x{orig_h})");
    println!(
        "[PREPROCESS] Tensor NCHW  : [1, 3, {MODEL_SIZE}, {MODEL_SIZE}] ({} floats)",
        tensor_nchw.len()
    );
    println!(
        "[PREPROCESS] Mau pixel(0) : R={:.3}, G={:.3}, B={:.3}",
        tensor_nchw[0],
        tensor_nchw[pixel_count],
        tensor_nchw[2 * pixel_count]
    );
    println!(
        "[OK] Hoan tat trong {:.1} ms -> {out_path}",
        started.elapsed().as_secs_f64() * 1000.0
    );

    Ok(())
}

// 3. Tải 1 ảnh mẫu (xe buýt & người chuẩn của Ultralytics YOLO) và chạy thử
// # 1. Tải ảnh mẫu (cờ -L tự động đi theo redirect 308)
// curl.exe -L -o sample.jpg "https://ultralytics.com/images/bus.jpg"

// # 2. Chạy tiền xử lý và mở ảnh kết quả
// cargo run -- sample.jpg
// Invoke-Item preprocessed_640x640.jpg

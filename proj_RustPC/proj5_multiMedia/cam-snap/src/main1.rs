// --- 1. IMPORT CÁC THƯ VIỆN CẦN THIẾT ---
use nokhwa::pixel_format::RgbFormat; // Định dạng giải mã khung hình sang RGB 24-bit
use nokhwa::utils::{ApiBackend, CameraIndex, RequestedFormat, RequestedFormatType}; // Cấu hình chọn camera & độ phân giải
use nokhwa::{query, Camera}; // Liệt kê và mở luồng Webcam
use std::env; // Đọc tham số dòng lệnh (`list` | `snap [idx]`)
use std::fs; // Tạo thư mục `snaps/` nếu chưa có
use std::path::PathBuf; // Ghép đường dẫn file đầu ra
use std::thread; // Chờ nhẹ để cảm biến camera tự cân bằng sáng
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

// Thư mục mặc định lưu ảnh chụp từ Webcam
const OUTPUT_DIR: &str = "snaps";

// Lấy mốc thời gian Unix (giây) để đặt tên file không bị trùng
fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

// --- 2. LỆNH 1: LIỆT KÊ TẤT CẢ WEBCAM TRÊN MÁY ---

fn list_cameras() -> Result<(), Box<dyn std::error::Error>> {
    // ApiBackend::Auto tự chọn Media Foundation trên Windows / V4L2 trên Linux
    let cameras = query(ApiBackend::Auto)?;
    if cameras.is_empty() {
        println!("Khong tim thay Webcam nao tren may.");
        return Ok(());
    }

    println!("Danh sach Webcam ({}):", cameras.len());
    for cam in cameras {
        println!(
            "  [{}] {} — {}",
            cam.index(),       // Chỉ số camera (0, 1, ...)
            cam.human_name(),  // Tên hiển thị của Webcam
            cam.description()  // Mô tả thiết bị
        );
    }
    Ok(())
}

// --- 3. LỆNH 2: MỞ WEBCAM VÀ CHỤP 1 TẤM ẢNH ---

fn snap_photo(cam_idx: u32) -> Result<(), Box<dyn std::error::Error>> {
    let index = CameraIndex::Index(cam_idx);
    // Yêu cầu định dạng có tốc độ khung hình cao nhất mà camera hỗ trợ, giải mã ra RGB
    let requested =
        RequestedFormat::new::<RgbFormat>(RequestedFormatType::AbsoluteHighestFrameRate);

    let mut camera = Camera::new(index, requested)?;
    println!(
        "[CAM] Dang mo: '{}' ({})",
        camera.info().human_name(),
        camera.resolution()
    );

    // Mở luồng đọc khung hình từ phần cứng Webcam
    camera.open_stream()?;

    // Bỏ qua vài khung hình đầu tiên (~400ms) để camera kịp tự động cân bằng sáng (Auto Exposure)
    for _ in 0..5 {
        let _ = camera.frame();
        thread::sleep(Duration::from_millis(80));
    }

    // Chụp khung hình chính thức và giải mã sang ImageBuffer RGB
    let t0 = Instant::now();
    let frame = camera.frame()?;
    let decoded = frame.decode_image::<RgbFormat>()?;
    let capture_ms = t0.elapsed().as_millis();

    // Đóng luồng camera ngay sau khi chụp xong (tắt đèn LED Webcam)
    camera.stop_stream()?;

    // Lưu ảnh ra thư mục snaps/
    fs::create_dir_all(OUTPUT_DIR)?;
    let out_path = PathBuf::from(OUTPUT_DIR).join(format!("snap_{}.jpg", now_secs()));
    decoded.save(&out_path)?;

    println!(
        "[OK] Da chup ({}x{}) trong {}ms -> {}",
        decoded.width(),
        decoded.height(),
        capture_ms,
        out_path.display()
    );
    Ok(())
}

// --- 4. HÀM MAIN ĐIỀU PHỐI LỆNH ---

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = env::args().collect();

    match args.get(1).map(String::as_str) {
        Some("list") => list_cameras()?,
        None | Some("snap") => {
            // Cho phép chọn chỉ số camera: `cargo run -- snap 0`
            let idx = args.get(2).and_then(|s| s.parse::<u32>().ok()).unwrap_or(0);
            snap_photo(idx)?;
        }
        Some(other) => {
            eprintln!("Lenh khong hop le: '{other}'. Ho tro: list | snap [camera_index]");
        }
    }

    Ok(())
}

// 4. Chạy và kiểm tra
// PowerShell

// # 1. Xem danh sách Webcam đang kết nối
// cargo run -- list

// # 2. Chụp 1 tấm ảnh từ Webcam mặc định [0]
// cargo run -- snap 0

// # 3. Mở thư mục xem ảnh vừa chụp
// explorer .\snaps

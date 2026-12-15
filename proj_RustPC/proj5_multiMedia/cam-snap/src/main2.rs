// Sang Bước 2 của cam-snap: thêm chế độ giám sát chuyển động (watch) — đọc liên tục khung hình từ Webcam, thu nhỏ sang ảnh xám 160x120 để so sánh sai khác pixel cực nhanh giữa 2 frame liên tiếp; khi vượt ngưỡng (--threshold) sẽ tự động lưu ảnh kèm thời gian chờ (--cooldown) để tránh lưu trùng hàng loạt.

use image::imageops::{self, FilterType}; // [M] Thu nhỏ & chuyển ảnh xám để so sánh chuyển động siêu nhanh
use image::{GrayImage, RgbImage}; // [M] Kiểu ảnh xám và ảnh màu RGB
use nokhwa::pixel_format::RgbFormat;
use nokhwa::utils::{ApiBackend, CameraIndex, RequestedFormat, RequestedFormatType};
use nokhwa::{query, Camera};
use std::env;
use std::fs;
use std::io::{self, Write}; // [M] In % chuyển động cập nhật liên tục trên 1 dòng (\r)
use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const OUTPUT_DIR: &str = "snaps";
const PIXEL_DIFF_MIN: u8 = 25; // [M] Độ lệch độ sáng tối thiểu (0..255) để coi 1 pixel là có thay đổi

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

// [M] Chuyển ảnh RGB gốc sang ảnh xám nhỏ 160x120 để giảm nhiễu cảm biến & tính toán < 1ms
fn to_small_gray(img: &RgbImage) -> GrayImage {
    let gray = imageops::grayscale(img);
    imageops::resize(&gray, 160, 120, FilterType::Nearest)
}

// [M] Tính % số pixel thay đổi giữa 2 khung hình xám liên tiếp
fn calc_motion_percent(prev: &GrayImage, curr: &GrayImage) -> f32 {
    let total = prev.as_raw().len();
    if total == 0 || total != curr.as_raw().len() {
        return 0.0;
    }

    let changed = prev
        .as_raw()
        .iter()
        .zip(curr.as_raw().iter())
        .filter(|(&a, &b)| a.abs_diff(b) > PIXEL_DIFF_MIN)
        .count();

    (changed as f32 / total as f32) * 100.0
}

fn list_cameras() -> Result<(), Box<dyn std::error::Error>> {
    let cameras = query(ApiBackend::Auto)?;
    if cameras.is_empty() {
        println!("Khong tim thay Webcam nao tren may.");
        return Ok(());
    }

    println!("Danh sach Webcam ({}):", cameras.len());
    for cam in cameras {
        println!(
            "  [{}] {} — {}",
            cam.index(),
            cam.human_name(),
            cam.description()
        );
    }
    Ok(())
}

fn snap_photo(cam_idx: u32) -> Result<(), Box<dyn std::error::Error>> {
    let index = CameraIndex::Index(cam_idx);
    let requested =
        RequestedFormat::new::<RgbFormat>(RequestedFormatType::AbsoluteHighestFrameRate);

    let mut camera = Camera::new(index, requested)?;
    println!(
        "[CAM] Dang mo: '{}' ({})",
        camera.info().human_name(),
        camera.resolution()
    );

    camera.open_stream()?;
    for _ in 0..5 {
        let _ = camera.frame();
        thread::sleep(Duration::from_millis(80));
    }

    let t0 = Instant::now();
    let frame = camera.frame()?;
    let decoded = frame.decode_image::<RgbFormat>()?;
    let capture_ms = t0.elapsed().as_millis();

    camera.stop_stream()?;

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

// [M] Chế độ giám sát chuyển động: tự động chụp lưu ảnh khi phát hiện người/vật di chuyển
fn watch_motion(
    cam_idx: u32,
    threshold_pct: f32,
    cooldown_secs: u64,
) -> Result<(), Box<dyn std::error::Error>> {
    let index = CameraIndex::Index(cam_idx);
    let requested =
        RequestedFormat::new::<RgbFormat>(RequestedFormatType::AbsoluteHighestFrameRate);

    let mut camera = Camera::new(index, requested)?;
    println!(
        "[WATCH] Dang giam sat '{}' ({}) | Nguong: {:.1}% | Cooldown: {}s",
        camera.info().human_name(),
        camera.resolution(),
        threshold_pct,
        cooldown_secs
    );
    println!("[WATCH] Bam Ctrl+C de dung giam sat.");

    camera.open_stream()?;
    fs::create_dir_all(OUTPUT_DIR)?;

    // Bỏ qua 8 frame đầu để camera ổn định ánh sáng trước khi lấy khung hình nền
    for _ in 0..8 {
        let _ = camera.frame();
        thread::sleep(Duration::from_millis(80));
    }

    let first_rgb = camera.frame()?.decode_image::<RgbFormat>()?;
    let mut prev_gray = to_small_gray(&first_rgb);
    let mut last_saved: Option<Instant> = None;
    let mut saved_count = 0_usize;

    loop {
        let frame = camera.frame()?;
        let curr_rgb = frame.decode_image::<RgbFormat>()?;
        let curr_gray = to_small_gray(&curr_rgb);

        let motion_pct = calc_motion_percent(&prev_gray, &curr_gray);
        prev_gray = curr_gray;

        // Kiểm tra xem đã qua thời gian cooldown từ lần chụp trước chưa
        let cooldown_ready = last_saved
            .map(|t| t.elapsed() >= Duration::from_secs(cooldown_secs))
            .unwrap_or(true);

        if motion_pct >= threshold_pct && cooldown_ready {
            saved_count += 1;
            let out_path = PathBuf::from(OUTPUT_DIR)
                .join(format!("motion_{}_{saved_count:03}.jpg", now_secs()));
            curr_rgb.save(&out_path)?;
            last_saved = Some(Instant::now());

            println!(
                "\n[MOTION #{saved_count:03}] Phat hien chuyen dong ({motion_pct:5.2}%) -> {}",
                out_path.display()
            );
        } else {
            print!(
                "\r[WATCH] Chuyen dong: {:5.2}% (nguong {:.1}%) | Da luu: {} tam   ",
                motion_pct, threshold_pct, saved_count
            );
            io::stdout().flush()?;
        }

        // Quét khoảng ~5 khung hình/giây -> nhẹ CPU nhưng vẫn bắt chuyển động rất nhạy
        thread::sleep(Duration::from_millis(200));
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = env::args().collect();

    match args.get(1).map(String::as_str) {
        Some("list") => list_cameras()?,
        None | Some("snap") => {
            let idx = args.get(2).and_then(|s| s.parse::<u32>().ok()).unwrap_or(0);
            snap_photo(idx)?;
        }
        // [M] Thêm lệnh: watch [cam_idx] [--threshold 3.0] [--cooldown 3]
        Some("watch") => {
            let mut cam_idx = 0_u32;
            let mut threshold_pct = 3.0_f32;
            let mut cooldown_secs = 3_u64;

            let mut i = 2;
            while i < args.len() {
                match args[i].as_str() {
                    "--threshold" => {
                        if let Some(v) = args.get(i + 1).and_then(|s| s.parse::<f32>().ok()) {
                            threshold_pct = v.clamp(0.1, 100.0);
                            i += 2;
                            continue;
                        }
                    }
                    "--cooldown" => {
                        if let Some(v) = args.get(i + 1).and_then(|s| s.parse::<u64>().ok()) {
                            cooldown_secs = v.max(1);
                            i += 2;
                            continue;
                        }
                    }
                    other if !other.starts_with("--") => {
                        if let Ok(idx) = other.parse::<u32>() {
                            cam_idx = idx;
                        }
                    }
                    _ => {}
                }
                i += 1;
            }

            watch_motion(cam_idx, threshold_pct, cooldown_secs)?;
        }
        Some(other) => {
            eprintln!(
                "Lenh khong hop le: '{other}'. Ho tro: list | snap [idx] | watch [idx] [--threshold 3.0] [--cooldown 3]"
            );
        }
    }

    Ok(())
}

// 2. Chạy và kiểm tra
// PowerShell

// # Bật giám sát chuyển động trên Webcam [0], ngưỡng 3.0%, cooldown 3 giây
// cargo run -- watch 0 --threshold 3.0 --cooldown 3
// Giữ yên khung hình: % chuyển động sẽ dao động quanh 0.0% – 0.5%.

// Thử vẫy tay trước Webcam: % vọt lên trên 3.0% và chương trình lập tức báo [MOTION #001] kèm lưu ảnh vào thư mục snaps\.

// Sang Bước 3 (bước cuối của cam-snap): vẽ khung đỏ bao quanh vùng có chuyển động (Motion Bounding Box) trực tiếp lên ảnh lưu khi phát hiện chuyển động, đồng thời thêm chế độ chụp định kỳ (timelapse) từ Webcam.

use image::imageops::{self, FilterType};
use image::{GrayImage, Rgb, RgbImage}; // [M] Thêm Rgb để vẽ khung đỏ (Motion Bounding Box)
use nokhwa::pixel_format::RgbFormat;
use nokhwa::utils::{ApiBackend, CameraIndex, RequestedFormat, RequestedFormatType};
use nokhwa::{query, Camera};
use std::env;
use std::fs;
use std::io::{self, Write};
use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const OUTPUT_DIR: &str = "snaps";
const PIXEL_DIFF_MIN: u8 = 25;
const SMALL_W: u32 = 160; // [M] Kích thước ảnh xám thu nhỏ dùng để dò chuyển động
const SMALL_H: u32 = 120;

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn to_small_gray(img: &RgbImage) -> GrayImage {
    let gray = imageops::grayscale(img);
    imageops::resize(&gray, SMALL_W, SMALL_H, FilterType::Nearest)
}

// [M] Trả về (% pixel thay đổi, tọa độ khung bao vùng chuyển động trên ảnh 160x120)
fn detect_motion(prev: &GrayImage, curr: &GrayImage) -> (f32, Option<(u32, u32, u32, u32)>) {
    let (w, h) = prev.dimensions();
    let total = (w * h) as usize;
    if total == 0 || curr.dimensions() != (w, h) {
        return (0.0, None);
    }

    let mut changed = 0_usize;
    let mut min_x = w;
    let mut min_y = h;
    let mut max_x = 0_u32;
    let mut max_y = 0_u32;

    for y in 0..h {
        for x in 0..w {
            let a = prev.get_pixel(x, y)[0];
            let b = curr.get_pixel(x, y)[0];
            if a.abs_diff(b) > PIXEL_DIFF_MIN {
                changed += 1;
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x);
                max_y = max_y.max(y);
            }
        }
    }

    let pct = (changed as f32 / total as f32) * 100.0;
    let bbox = if changed > 0 {
        Some((min_x, min_y, max_x, max_y))
    } else {
        None
    };
    (pct, bbox)
}

// [M] Phóng to tọa độ khung từ ảnh 160x120 lên ảnh gốc rồi vẽ viền đỏ dày 4px
fn draw_motion_box(img: &mut RgbImage, small_bbox: (u32, u32, u32, u32)) {
    let (w, h) = img.dimensions();
    let (sx1, sy1, sx2, sy2) = small_bbox;

    let x1 = ((sx1 as f32 / SMALL_W as f32) * w as f32) as u32;
    let y1 = ((sy1 as f32 / SMALL_H as f32) * h as f32) as u32;
    let x2 = (((sx2 + 1) as f32 / SMALL_W as f32) * w as f32).min((w - 1) as f32) as u32;
    let y2 = (((sy2 + 1) as f32 / SMALL_H as f32) * h as f32).min((h - 1) as f32) as u32;

    let red = Rgb([255, 40, 40]);
    let thickness = 4_u32;

    // Vẽ cạnh trên & cạnh dưới
    for x in x1..=x2 {
        for t in 0..thickness {
            if y1 + t < h {
                img.put_pixel(x, y1 + t, red);
            }
            if y2 >= t {
                img.put_pixel(x, y2 - t, red);
            }
        }
    }
    // Vẽ cạnh trái & cạnh phải
    for y in y1..=y2 {
        for t in 0..thickness {
            if x1 + t < w {
                img.put_pixel(x1 + t, y, red);
            }
            if x2 >= t {
                img.put_pixel(x2 - t, y, red);
            }
        }
    }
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

fn watch_motion(
    cam_idx: u32,
    threshold_pct: f32,
    cooldown_secs: u64,
    draw_box: bool, // [M] Tùy chọn vẽ khung đỏ lên vùng chuyển động
) -> Result<(), Box<dyn std::error::Error>> {
    let index = CameraIndex::Index(cam_idx);
    let requested =
        RequestedFormat::new::<RgbFormat>(RequestedFormatType::AbsoluteHighestFrameRate);

    let mut camera = Camera::new(index, requested)?;
    println!(
        "[WATCH] Dang giam sat '{}' ({}) | Nguong: {:.1}% | Cooldown: {}s | Box: {}",
        camera.info().human_name(),
        camera.resolution(),
        threshold_pct,
        cooldown_secs,
        if draw_box { "BAT" } else { "TAT" }
    );
    println!("[WATCH] Bam Ctrl+C de dung giam sat.");

    camera.open_stream()?;
    fs::create_dir_all(OUTPUT_DIR)?;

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
        let mut curr_rgb = frame.decode_image::<RgbFormat>()?;
        let curr_gray = to_small_gray(&curr_rgb);

        // [M] Nhận cả % chuyển động và tọa độ khung bao (bbox)
        let (motion_pct, bbox) = detect_motion(&prev_gray, &curr_gray);
        prev_gray = curr_gray;

        let cooldown_ready = last_saved
            .map(|t| t.elapsed() >= Duration::from_secs(cooldown_secs))
            .unwrap_or(true);

        if motion_pct >= threshold_pct && cooldown_ready {
            saved_count += 1;
            // [M] Vẽ khung đỏ bao quanh vùng có người/vật di chuyển
            if draw_box {
                if let Some(box_coords) = bbox {
                    draw_motion_box(&mut curr_rgb, box_coords);
                }
            }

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

        thread::sleep(Duration::from_millis(200));
    }
}

// [M] Chế độ chụp ảnh định kỳ (timelapse) từ Webcam
fn run_timelapse(
    cam_idx: u32,
    interval_secs: u64,
    count: Option<usize>,
) -> Result<(), Box<dyn std::error::Error>> {
    let index = CameraIndex::Index(cam_idx);
    let requested =
        RequestedFormat::new::<RgbFormat>(RequestedFormatType::AbsoluteHighestFrameRate);

    let mut camera = Camera::new(index, requested)?;
    println!(
        "[TIMELAPSE] '{}' ({}) | Chu ky: {}s | So tam: {} (Ctrl+C de dung)",
        camera.info().human_name(),
        camera.resolution(),
        interval_secs,
        count.map_or_else(|| "vo han".into(), |n| n.to_string())
    );

    camera.open_stream()?;
    fs::create_dir_all(OUTPUT_DIR)?;

    for _ in 0..5 {
        let _ = camera.frame();
        thread::sleep(Duration::from_millis(80));
    }

    let mut shot = 1_usize;
    loop {
        let frame = camera.frame()?;
        let rgb = frame.decode_image::<RgbFormat>()?;
        let out_path =
            PathBuf::from(OUTPUT_DIR).join(format!("cam_tl_{shot:03}_{}.jpg", now_secs()));
        rgb.save(&out_path)?;
        println!(
            "[#{shot:03}] ({}x{}) -> {}",
            rgb.width(),
            rgb.height(),
            out_path.display()
        );

        if let Some(max_shots) = count {
            if shot >= max_shots {
                break;
            }
        }
        shot += 1;
        thread::sleep(Duration::from_secs(interval_secs));
    }

    camera.stop_stream()?;
    println!("[TIMELAPSE] Hoan tat {shot} tam.");
    Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = env::args().collect();

    match args.get(1).map(String::as_str) {
        Some("list") => list_cameras()?,
        None | Some("snap") => {
            let idx = args.get(2).and_then(|s| s.parse::<u32>().ok()).unwrap_or(0);
            snap_photo(idx)?;
        }
        Some("watch") => {
            let mut cam_idx = 0_u32;
            let mut threshold_pct = 3.0_f32;
            let mut cooldown_secs = 3_u64;
            let mut draw_box = true; // [M] Mặc định bật vẽ khung đỏ (tắt bằng --no-box)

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
                    "--no-box" => draw_box = false,
                    other if !other.starts_with("--") => {
                        if let Ok(idx) = other.parse::<u32>() {
                            cam_idx = idx;
                        }
                    }
                    _ => {}
                }
                i += 1;
            }

            watch_motion(cam_idx, threshold_pct, cooldown_secs, draw_box)?;
        }
        // [M] Thêm lệnh: timelapse [cam_idx] [--interval 5] [--count 10]
        Some("timelapse") => {
            let mut cam_idx = 0_u32;
            let mut interval_secs = 3_u64;
            let mut count: Option<usize> = None;

            let mut i = 2;
            while i < args.len() {
                match args[i].as_str() {
                    "--interval" => {
                        if let Some(v) = args.get(i + 1).and_then(|s| s.parse::<u64>().ok()) {
                            interval_secs = v.max(1);
                            i += 2;
                            continue;
                        }
                    }
                    "--count" => {
                        if let Some(v) = args.get(i + 1).and_then(|s| s.parse::<usize>().ok()) {
                            count = Some(v.max(1));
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

            run_timelapse(cam_idx, interval_secs, count)?;
        }
        Some(other) => {
            eprintln!(
                "Lenh khong hop le: '{other}'. Ho tro: list | snap [idx] | watch [idx] [--threshold 3.0] [--cooldown 3] [--no-box] | timelapse [idx] [--interval 3] [--count 5]"
            );
        }
    }

    Ok(())
}

// 2. Chạy và kiểm tra
// PowerShell

// # 1. Giám sát chuyển động có vẽ khung đỏ bao quanh vùng di chuyển
// cargo run -- watch 0 --threshold 3.0 --cooldown 3

// # 2. Chụp liên tục 3 tấm, mỗi tấm cách nhau 2 giây
// cargo run -- timelapse 0 --interval 2 --count 3

// # 3. Mở thư mục snaps xem ảnh có khung đỏ
// explorer .\snaps

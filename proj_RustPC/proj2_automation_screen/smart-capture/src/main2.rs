// Sang Bước 2 của smart-capture: thêm tính năng chụp từng cửa sổ ứng dụng cụ thể (Window::all()), cắt vùng ảnh (--crop x,y,w,h) và nén lưu ra JPEG (--quality) (giúp dung lượng nhẹ hơn và lưu nhanh hơn PNG nhiều lần).

use image::codecs::jpeg::JpegEncoder; // [M] Bộ nén ảnh JPEG có chỉnh mức chất lượng (1..=100)
use image::{imageops, DynamicImage, RgbaImage}; // [M] Xử lý cắt ảnh (crop) và đổi RGBA -> RGB cho JPEG
use std::env;
use std::fs::{self, File}; // [M] Mở file đầu ra cho JpegEncoder
use std::path::PathBuf;
use std::time::{Instant, SystemTime, UNIX_EPOCH};
use xcap::{Monitor, Window}; // [M] Thêm Window để liệt kê và chụp từng cửa sổ ứng dụng

const OUTPUT_DIR: &str = "captures";

// [M] Gom các tùy chọn xử lý ảnh (--crop, --quality) vào 1 struct
#[derive(Default)]
struct CaptureOpts {
    crop: Option<(u32, u32, u32, u32)>, // (x, y, width, height)
    jpeg_quality: Option<u8>,           // Nếu có -> lưu .jpg thay vì .png
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

// [M] Phân tích chuỗi "x,y,w,h" từ tham số --crop
fn parse_crop(s: &str) -> Result<(u32, u32, u32, u32), Box<dyn std::error::Error>> {
    let parts: Vec<u32> = s
        .split(',')
        .map(|p| p.trim().parse::<u32>())
        .collect::<Result<_, _>>()?;
    if parts.len() != 4 || parts[2] == 0 || parts[3] == 0 {
        return Err("Dinh dang --crop phai la x,y,w,h (w, h > 0)".into());
    }
    Ok((parts[0], parts[1], parts[2], parts[3]))
}

// [M] Đọc các cờ --crop và --quality từ dòng lệnh
fn parse_opts(args: &[String]) -> Result<CaptureOpts, Box<dyn std::error::Error>> {
    let mut opts = CaptureOpts::default();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--crop" => {
                let val = args.get(i + 1).ok_or("Thieu gia tri cho --crop x,y,w,h")?;
                opts.crop = Some(parse_crop(val)?);
                i += 2;
            }
            "--quality" => {
                let val = args
                    .get(i + 1)
                    .ok_or("Thieu gia tri cho --quality (1-100)")?;
                let q = val.parse::<u8>()?.clamp(1, 100);
                opts.jpeg_quality = Some(q);
                i += 2;
            }
            _ => i += 1,
        }
    }
    Ok(opts)
}

// [M] Cắt ảnh (nếu có --crop) rồi lưu ra PNG hoặc JPEG (nếu có --quality)
fn save_processed_image(
    mut img: RgbaImage,
    prefix: &str,
    opts: &CaptureOpts,
) -> Result<(PathBuf, u32, u32, u128), Box<dyn std::error::Error>> {
    if let Some((x, y, w, h)) = opts.crop {
        if x >= img.width() || y >= img.height() {
            return Err(format!(
                "Toa do crop ({x}, {y}) vuot qua kich thuoc anh ({}x{})",
                img.width(),
                img.height()
            )
            .into());
        }
        // Tự động kẹp kích thước cắt không vượt mép ảnh
        let safe_w = w.min(img.width() - x);
        let safe_h = h.min(img.height() - y);
        img = imageops::crop_imm(&img, x, y, safe_w, safe_h).to_image();
    }

    fs::create_dir_all(OUTPUT_DIR)?;
    let (w, h) = (img.width(), img.height());
    let t1 = Instant::now();

    let out_path = if let Some(quality) = opts.jpeg_quality {
        let path = PathBuf::from(OUTPUT_DIR).join(format!("{prefix}_{}.jpg", now_secs()));
        // JPEG không hỗ trợ kênh trong suốt (Alpha) -> chuyển RGBA sang RGB trước khi nén
        let rgb = DynamicImage::ImageRgba8(img).to_rgb8();
        let mut file = File::create(&path)?;
        let mut encoder = JpegEncoder::new_with_quality(&mut file, quality);
        encoder.encode_image(&rgb)?;
        path
    } else {
        let path = PathBuf::from(OUTPUT_DIR).join(format!("{prefix}_{}.png", now_secs()));
        img.save(&path)?;
        path
    };

    Ok((out_path, w, h, t1.elapsed().as_millis()))
}

fn list_monitors() -> Result<(), Box<dyn std::error::Error>> {
    let monitors = Monitor::all()?;
    if monitors.is_empty() {
        println!("Khong tim thay man hinh nao.");
        return Ok(());
    }

    println!("Danh sach man hinh ({}):", monitors.len());
    for (idx, m) in monitors.iter().enumerate() {
        let primary_tag = if m.is_primary() { " [PRIMARY]" } else { "" };
        println!(
            "  [{idx}] {} — {}x{} tai ({}, {}){}",
            m.name(),
            m.width(),
            m.height(),
            m.x(),
            m.y(),
            primary_tag
        );
    }
    Ok(())
}

// [M] Liệt kê các cửa sổ ứng dụng đang mở (bỏ qua cửa sổ ẩn/thu nhỏ hoặc kích thước 0)
fn list_windows() -> Result<(), Box<dyn std::error::Error>> {
    let windows = Window::all()?;
    println!("Danh sach cua so dang mo:");
    let mut count = 0;
    for w in windows {
        if w.is_minimized() || w.width() == 0 || w.height() == 0 || w.title().trim().is_empty() {
            continue;
        }
        println!(
            "  - [{}] \"{}\" ({}x{})",
            w.app_name(),
            w.title(),
            w.width(),
            w.height()
        );
        count += 1;
    }
    if count == 0 {
        println!("  (Khong co cua so nao dang hien thi)");
    }
    Ok(())
}

fn capture_screen(
    monitor_idx: Option<usize>,
    opts: &CaptureOpts, // [M] Nhận thêm tùy chọn crop/quality
) -> Result<(), Box<dyn std::error::Error>> {
    let monitors = Monitor::all()?;
    if monitors.is_empty() {
        eprintln!("Loi: Khong tim thay man hinh nao de chup.");
        return Ok(());
    }

    let target = match monitor_idx {
        Some(idx) => monitors
            .get(idx)
            .ok_or_else(|| format!("Khong ton tai man hinh [{idx}]"))?,
        None => monitors
            .iter()
            .find(|m| m.is_primary())
            .unwrap_or(&monitors[0]),
    };

    let t0 = Instant::now();
    let img = target.capture_image()?;
    let capture_ms = t0.elapsed().as_millis();

    // [M] Dùng hàm xử lý & lưu chung
    let (out_path, w, h, save_ms) = save_processed_image(img, "screen", opts)?;

    println!(
        "[OK] Da chup '{}' ({w}x{h}) -> {}",
        target.name(),
        out_path.display()
    );
    println!(
        "[INFO] Thoi gian: chup {}ms | luu {}ms",
        capture_ms, save_ms
    );
    Ok(())
}

// [M] Chụp một cửa sổ cụ thể theo từ khóa khớp với tiêu đề (title) hoặc tên app
fn capture_window(keyword: &str, opts: &CaptureOpts) -> Result<(), Box<dyn std::error::Error>> {
    let needle = keyword.to_lowercase();
    let windows = Window::all()?;

    let target = windows.into_iter().find(|w| {
        !w.is_minimized()
            && w.width() > 0
            && w.height() > 0
            && (w.title().to_lowercase().contains(&needle)
                || w.app_name().to_lowercase().contains(&needle))
    });

    let Some(win) = target else {
        eprintln!("Khong tim thay cua so dang mo nao khop voi '{keyword}'.");
        return Ok(());
    };

    let t0 = Instant::now();
    let img = win.capture_image()?;
    let capture_ms = t0.elapsed().as_millis();

    let (out_path, w, h, save_ms) = save_processed_image(img, "window", opts)?;

    println!(
        "[OK] Da chup cua so \"{}\" ({w}x{h}) -> {}",
        win.title(),
        out_path.display()
    );
    println!(
        "[INFO] Thoi gian: chup {}ms | luu {}ms",
        capture_ms, save_ms
    );
    Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = env::args().collect();

    match args.get(1).map(String::as_str) {
        None | Some("screen") => {
            let idx = args
                .get(2)
                .filter(|s| !s.starts_with("--"))
                .and_then(|s| s.parse::<usize>().ok());
            let opts = parse_opts(&args[2..])?; // [M]
            capture_screen(idx, &opts)?;
        }
        Some("monitors") => list_monitors()?,
        // [M] Thêm lệnh liệt kê và chụp cửa sổ
        Some("windows") => list_windows()?,
        Some("window") => {
            let Some(keyword) = args.get(2).filter(|s| !s.starts_with("--")) else {
                eprintln!(
                    "Cach dung: cargo run -- window <tu_khoa> [--crop x,y,w,h] [--quality 80]"
                );
                return Ok(());
            };
            let opts = parse_opts(&args[3..])?;
            capture_window(keyword, &opts)?;
        }
        Some(other) => {
            eprintln!(
                "Lenh khong hop le: '{other}'. Ho tro: monitors | windows | screen [idx] [--crop x,y,w,h] [--quality 1-100] | window <tu_khoa> [--crop ...] [--quality ...]"
            );
        }
    }

    Ok(())
}

// 2. Chạy và kiểm tra
// PowerShell

// # 1. Xem danh sách các cửa sổ đang mở
// cargo run -- windows

// # 2. Chụp riêng 1 cửa sổ (vd: PowerShell, Code, Chrome, Notepad) và nén sang JPEG chất lượng 80
// cargo run -- window "Code" --quality 80

// # 3. Chụp màn hình chính nhưng chỉ cắt góc trên-trái 800x600 và lưu JPEG
// cargo run -- screen --crop 0,0,800,600 --quality 85
// Bạn sẽ thấy thời gian lưu JPEG giảm mạnh từ ~1700ms (PNG) xuống chỉ còn vài chục ms.

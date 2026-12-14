// Sang Bước 3 (bước cuối của smart-capture): thêm chế độ chụp liên tục (timelapse) theo chu kỳ (--interval, --count) và đóng khung viền + đóng dấu thời gian (--watermark) trực tiếp lên pixel ảnh (dùng font pixel 3x5 nhúng sẵn nên không cần file .ttf ngoài).

use image::codecs::jpeg::JpegEncoder;
use image::{imageops, DynamicImage, Rgba, RgbaImage}; // [M] Thêm Rgba để vẽ viền và chữ pixel watermark
use std::env;
use std::fs::{self, File};
use std::path::PathBuf;
use std::thread; // [M] Ngủ giữa các nhịp chụp timelapse
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH}; // [M] Thêm Duration
use xcap::{Monitor, Window};

const OUTPUT_DIR: &str = "captures";

#[derive(Default)]
struct CaptureOpts {
    crop: Option<(u32, u32, u32, u32)>,
    jpeg_quality: Option<u8>,
    watermark: bool, // [M] Bật vẽ viền + đóng dấu thời gian góc dưới-phải
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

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
            "--watermark" => {
                // [M] Cờ bật watermark
                opts.watermark = true;
                i += 1;
            }
            _ => i += 1,
        }
    }
    Ok(opts)
}

// [M] Bộ ký tự pixel 3x5 nhúng sẵn (chữ số 0-9 và chữ RUSTPC) để vẽ dấu thời gian không cần file font
fn glyph_3x5(ch: char) -> [u8; 5] {
    match ch {
        '0' => [0b111, 0b101, 0b101, 0b101, 0b111],
        '1' => [0b010, 0b110, 0b010, 0b010, 0b111],
        '2' => [0b111, 0b001, 0b111, 0b100, 0b111],
        '3' => [0b111, 0b001, 0b111, 0b001, 0b111],
        '4' => [0b101, 0b101, 0b111, 0b001, 0b001],
        '5' => [0b111, 0b100, 0b111, 0b001, 0b111],
        '6' => [0b111, 0b100, 0b111, 0b101, 0b111],
        '7' => [0b111, 0b001, 0b001, 0b010, 0b010],
        '8' => [0b111, 0b101, 0b111, 0b101, 0b111],
        '9' => [0b111, 0b101, 0b111, 0b001, 0b111],
        'R' => [0b110, 0b101, 0b110, 0b101, 0b101],
        'U' => [0b101, 0b101, 0b101, 0b101, 0b111],
        'S' => [0b111, 0b100, 0b111, 0b001, 0b111],
        'T' => [0b111, 0b010, 0b010, 0b010, 0b010],
        'P' => [0b111, 0b101, 0b111, 0b100, 0b100],
        'C' => [0b111, 0b100, 0b100, 0b100, 0b111],
        '-' => [0b000, 0b000, 0b111, 0b000, 0b000],
        _ => [0b000, 0b000, 0b000, 0b000, 0b000],
    }
}

// [M] Vẽ viền xanh Cyan 4px + nền tối bán trong suốt + chữ watermark ở góc dưới-phải
fn apply_watermark(img: &mut RgbaImage, label: &str) {
    let (w, h) = (img.width(), img.height());
    let border = 4_u32;
    let border_color = Rgba([0, 200, 255, 255]);

    // 1. Vẽ khung viền 4 cạnh
    for x in 0..w {
        for y in 0..border.min(h) {
            img.put_pixel(x, y, border_color);
            img.put_pixel(x, h - 1 - y, border_color);
        }
    }
    for y in 0..h {
        for x in 0..border.min(w) {
            img.put_pixel(x, y, border_color);
            img.put_pixel(w - 1 - x, y, border_color);
        }
    }

    // 2. Tính kích thước hộp nền watermark ở góc dưới-phải
    let scale = 3_u32;
    let char_step = 4 * scale;
    let text_w = (label.len() as u32) * char_step;
    let text_h = 5 * scale;
    let pad = 10_u32;
    let box_w = text_w + pad * 2;
    let box_h = text_h + pad * 2;
    if w <= box_w + 16 || h <= box_h + 16 {
        return; // Ảnh quá nhỏ -> chỉ giữ viền
    }

    let bx = w - box_w - 12;
    let by = h - box_h - 12;

    // Trộn màu nền tối bán trong suốt (alpha ~65%)
    for y in by..(by + box_h) {
        for x in bx..(bx + box_w) {
            let p = img.get_pixel(x, y).0;
            img.put_pixel(
                x,
                y,
                Rgba([
                    (p[0] as u16 * 35 / 100) as u8,
                    (p[1] as u16 * 35 / 100) as u8,
                    (p[2] as u16 * 35 / 100) as u8,
                    255,
                ]),
            );
        }
    }

    // 3. Vẽ từng ký tự pixel màu trắng lên hộp nền
    let text_color = Rgba([255, 255, 255, 255]);
    for (idx, ch) in label.chars().enumerate() {
        let rows = glyph_3x5(ch.to_ascii_uppercase());
        let ox = bx + pad + (idx as u32) * char_step;
        let oy = by + pad;
        for (ry, bits) in rows.iter().enumerate() {
            for rx in 0..3_u32 {
                if (bits >> (2 - rx)) & 1 == 1 {
                    for sy in 0..scale {
                        for sx in 0..scale {
                            img.put_pixel(
                                ox + rx * scale + sx,
                                oy + (ry as u32) * scale + sy,
                                text_color,
                            );
                        }
                    }
                }
            }
        }
    }
}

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
        let safe_w = w.min(img.width() - x);
        let safe_h = h.min(img.height() - y);
        img = imageops::crop_imm(&img, x, y, safe_w, safe_h).to_image();
    }

    let ts = now_secs();
    // [M] Đóng khung viền + dấu thời gian nếu người dùng bật --watermark
    if opts.watermark {
        apply_watermark(&mut img, &format!("RUSTPC-{ts}"));
    }

    fs::create_dir_all(OUTPUT_DIR)?;
    let (w, h) = (img.width(), img.height());
    let t1 = Instant::now();

    let out_path = if let Some(quality) = opts.jpeg_quality {
        let path = PathBuf::from(OUTPUT_DIR).join(format!("{prefix}_{ts}.jpg"));
        let rgb = DynamicImage::ImageRgba8(img).to_rgb8();
        let mut file = File::create(&path)?;
        let mut encoder = JpegEncoder::new_with_quality(&mut file, quality);
        encoder.encode_image(&rgb)?;
        path
    } else {
        let path = PathBuf::from(OUTPUT_DIR).join(format!("{prefix}_{ts}.png"));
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
    opts: &CaptureOpts,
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

// [M] Chụp màn hình liên tục theo chu kỳ (timelapse)
fn run_timelapse(
    interval_secs: u64,
    count: Option<usize>,
    opts: &CaptureOpts,
) -> Result<(), Box<dyn std::error::Error>> {
    let monitors = Monitor::all()?;
    if monitors.is_empty() {
        eprintln!("Loi: Khong tim thay man hinh nao de chup.");
        return Ok(());
    }
    let target = monitors
        .iter()
        .find(|m| m.is_primary())
        .unwrap_or(&monitors[0]);

    println!(
        "[TIMELAPSE] Chup '{}' moi {}s | So tam: {} (Ctrl+C de dung)",
        target.name(),
        interval_secs,
        count.map_or_else(|| "vo han".into(), |n| n.to_string())
    );

    let mut shot = 1_usize;
    loop {
        let img = target.capture_image()?;
        let prefix = format!("tl_{shot:03}");
        let (out_path, w, h, save_ms) = save_processed_image(img, &prefix, opts)?;
        println!(
            "[#{shot:03}] {w}x{h} -> {} (luu {save_ms}ms)",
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

    println!("[TIMELAPSE] Hoan tat {shot} tam.");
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
            let opts = parse_opts(&args[2..])?;
            capture_screen(idx, &opts)?;
        }
        Some("monitors") => list_monitors()?,
        Some("windows") => list_windows()?,
        Some("window") => {
            let Some(keyword) = args.get(2).filter(|s| !s.starts_with("--")) else {
                eprintln!("Cach dung: cargo run -- window <tu_khoa> [--crop x,y,w,h] [--quality 80] [--watermark]");
                return Ok(());
            };
            let opts = parse_opts(&args[3..])?;
            capture_window(keyword, &opts)?;
        }
        // [M] Thêm lệnh timelapse [--interval N] [--count N] [--crop ...] [--quality N] [--watermark]
        Some("timelapse") => {
            let mut interval_secs = 2_u64;
            let mut count: Option<usize> = None;
            let mut i = 2;
            while i < args.len() {
                match args[i].as_str() {
                    "--interval" => {
                        if let Some(val) = args.get(i + 1).and_then(|s| s.parse::<u64>().ok()) {
                            interval_secs = val.max(1);
                            i += 2;
                            continue;
                        }
                    }
                    "--count" => {
                        if let Some(val) = args.get(i + 1).and_then(|s| s.parse::<usize>().ok()) {
                            count = Some(val.max(1));
                            i += 2;
                            continue;
                        }
                    }
                    _ => {}
                }
                i += 1;
            }
            let opts = parse_opts(&args[2..])?;
            run_timelapse(interval_secs, count, &opts)?;
        }
        Some(other) => {
            eprintln!(
                "Lenh khong hop le: '{other}'. Ho tro: monitors | windows | screen | window <tu_khoa> | timelapse [--interval N] [--count N] [--crop ...] [--quality 1-100] [--watermark]"
            );
        }
    }

    Ok(())
}

// 2. Chạy và kiểm tra
// PowerShell

// # 1. Chụp 1 tấm màn hình có viền xanh + dấu thời gian góc dưới-phải, lưu JPEG
// cargo run -- screen --quality 85 --watermark

// # 2. Chụp liên tục 3 tấm, mỗi tấm cách nhau 2 giây, có watermark
// cargo run -- timelapse --interval 2 --count 3 --quality 80 --watermark

// # 3. Mở thư mục captures để xem kết quả
// explorer .\captures

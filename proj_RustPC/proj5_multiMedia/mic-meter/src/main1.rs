// --- 1. IMPORT CÁC THƯ VIỆN CẦN THIẾT ---
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait}; // Các trait cốt lõi để mở thiết bị và chạy luồng âm thanh
use cpal::SampleFormat; // Kiểu dữ liệu mẫu âm thanh của card (F32, I16, U16)
use std::io::{self, Write}; // In thanh VU-meter đè trên cùng 1 dòng (\r)
use std::sync::{Arc, Mutex}; // Chia sẻ mức âm lượng (RMS) an toàn giữa luồng audio và luồng chính
use std::thread; // Ngủ 50ms mỗi nhịp vẽ trên console
use std::time::Duration;

// --- 2. HÀM TÍNH TOÁN ÂM THANH (RMS & DECIBEL) ---

// Tính giá trị hiệu dụng RMS (Root Mean Square) từ mảng mẫu âm thanh chuẩn hóa [-1.0, 1.0]
fn calc_rms(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum_sq: f32 = samples.iter().map(|&s| s * s).sum();
    (sum_sq / samples.len() as f32).sqrt()
}

// Chuyển đổi RMS (0.0 .. 1.0) sang đơn vị Decibel (dBFS: -60.0 dB đến 0.0 dB)
fn rms_to_db(rms: f32) -> f32 {
    if rms <= 1e-6 {
        -60.0
    } else {
        (20.0 * rms.log10()).clamp(-60.0, 0.0)
    }
}

// --- 3. HÀM MAIN: MỞ MICRO & ĐỌC LUỒNG ÂM THANH THỜI GIAN THỰC ---

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // 1. Lấy audio host mặc định của hệ điều hành (trên Windows là WASAPI)
    let host = cpal::default_host();

    // Liệt kê tất cả các thiết bị thu âm (micro) đang có trên máy
    println!("Cac thiet bi micro tim thay:");
    if let Ok(devices) = host.input_devices() {
        for (i, dev) in devices.enumerate() {
            let name = dev.name().unwrap_or_else(|_| "Unknown".into());
            println!("  [{i}] {name}");
        }
    }

    // 2. Chọn micro mặc định của Windows
    let device = host
        .default_input_device()
        .ok_or("Khong tim thay micro mac dinh nao tren may!")?;
    let dev_name = device.name().unwrap_or_else(|_| "Default Mic".into());

    // Lấy cấu hình thu âm mặc định (tần số lấy mẫu, số kênh, kiểu dữ liệu)
    let config = device.default_input_config()?;
    println!("\nDang su dung: '{dev_name}'");
    println!(
        "Cau hinh: {} Hz | {} kenh | {:?}\n",
        config.sample_rate().0,
        config.channels(),
        config.sample_format()
    );

    // Biến chia sẻ mức RMS mới nhất từ callback âm thanh sang vòng lặp in màn hình
    let shared_rms = Arc::new(Mutex::new(0.0_f32));
    let rms_for_cb = Arc::clone(&shared_rms);

    let err_fn = |err| eprintln!("\n[LOI AUDIO STREAM] {err}");

    // 3. Khởi tạo luồng thu âm tùy theo định dạng mẫu mà card âm thanh trả về
    let stream = match config.sample_format() {
        SampleFormat::F32 => device.build_input_stream(
            &config.into(),
            move |data: &[f32], _| {
                let rms = calc_rms(data);
                if let Ok(mut guard) = rms_for_cb.lock() {
                    *guard = rms;
                }
            },
            err_fn,
            None,
        )?,
        SampleFormat::I16 => device.build_input_stream(
            &config.into(),
            move |data: &[i16], _| {
                // Chuẩn hóa i16 (-32768..32767) về khoảng [-1.0, 1.0]
                let norm: Vec<f32> = data.iter().map(|&s| s as f32 / 32768.0).collect();
                let rms = calc_rms(&norm);
                if let Ok(mut guard) = rms_for_cb.lock() {
                    *guard = rms;
                }
            },
            err_fn,
            None,
        )?,
        SampleFormat::U16 => device.build_input_stream(
            &config.into(),
            move |data: &[u16], _| {
                // Chuẩn hóa u16 (0..65535) về khoảng [-1.0, 1.0]
                let norm: Vec<f32> = data
                    .iter()
                    .map(|&s| (s as f32 - 32768.0) / 32768.0)
                    .collect();
                let rms = calc_rms(&norm);
                if let Ok(mut guard) = rms_for_cb.lock() {
                    *guard = rms;
                }
            },
            err_fn,
            None,
        )?,
        other => return Err(format!("Khong ho tro dinh dang mau: {other:?}").into()),
    };

    // 4. Bắt đầu thu âm (chạy trên luồng audio ưu tiên cao của OS)
    stream.play()?;
    println!("Hay thu noi vao micro hoac vo tay (Ctrl+C de dung):");

    // 5. Vòng lặp chính vẽ thanh VU-meter đơn giản trên 1 dòng console (20 FPS)
    let bar_width = 40_usize;
    loop {
        let rms = *shared_rms.lock().unwrap();
        let db = rms_to_db(rms);

        // Quy đổi dB (-60..0) sang tỉ lệ 0.0..1.0 để vẽ độ dài thanh
        let level = ((db + 60.0) / 60.0).clamp(0.0, 1.0);
        let filled = (level * bar_width as f32).round() as usize;
        let empty = bar_width.saturating_sub(filled);

        print!(
            "\rMIC [{}{}] {:6.1} dB",
            "#".repeat(filled),
            "-".repeat(empty),
            db
        );
        io::stdout().flush()?;

        thread::sleep(Duration::from_millis(50));
    }
}

// 4. Chạy và kiểm tra
// PowerShell

// cargo run
// Thử nói vào micro hoặc vỗ tay: thanh [######--------] và chỉ số dB sẽ nhảy theo thời gian thực.

// Bấm Ctrl+C để dừng.

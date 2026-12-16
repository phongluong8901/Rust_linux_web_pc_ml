use cpal::traits::{DeviceTrait, HostTrait, StreamTrait}; // Truy cập danh sách thiết bị, cấu hình định dạng và điều khiển luồng thu
use hound::{SampleFormat, WavSpec, WavWriter}; // Ghi dữ liệu mẫu âm thanh ra file .wav chuẩn
use std::env; // Đọc thời lượng thu âm (giây) từ dòng lệnh (mặc định 4 giây)
use std::error::Error; // Kiểu lỗi tổng quát cho hàm main
use std::sync::{Arc, Mutex}; // Chia sẻ bộ đệm mẫu âm thanh an toàn giữa callback audio và luồng chính
use std::thread; // Tạm dừng luồng chính trong lúc thu âm
use std::time::Duration; // Biểu diễn khoảng thời gian thu âm

const WHISPER_SAMPLE_RATE: u32 = 16_000; // Whisper yêu cầu tần số lấy mẫu chuẩn 16kHz

// Nội suy tuyến tính chuyển mẫu âm thanh từ tần số gốc của micro (vd: 48000Hz) về 16000Hz mono
fn resample_to_16k_mono(input: &[f32], src_rate: u32, channels: u16) -> Vec<f32> {
    let ch = (channels.max(1)) as usize;
    if input.is_empty() {
        return Vec::new();
    }

    // Gộp các kênh (stereo/multichannel) thành 1 kênh mono trung bình
    let mono: Vec<f32> = input
        .chunks(ch)
        .map(|frame| frame.iter().copied().sum::<f32>() / (frame.len() as f32))
        .collect();

    if src_rate == WHISPER_SAMPLE_RATE {
        return mono;
    }

    let ratio = (src_rate as f64) / (WHISPER_SAMPLE_RATE as f64);
    let out_len = ((mono.len() as f64) / ratio).floor() as usize;
    let mut output = Vec::with_capacity(out_len);

    for i in 0..out_len {
        let src_pos = (i as f64) * ratio;
        let idx0 = src_pos.floor() as usize;
        let idx1 = (idx0 + 1).min(mono.len() - 1);
        let frac = (src_pos - (idx0 as f64)) as f32;
        let sample = mono[idx0] * (1.0 - frac) + mono[idx1] * frac;
        output.push(sample.clamp(-1.0, 1.0));
    }

    output
}

// Lưu mảng mẫu f32 mono 16kHz ra file WAV chuẩn PCM 16-bit
fn save_wav_16k_mono(path: &str, samples: &[f32]) -> Result<(), Box<dyn Error>> {
    let spec = WavSpec {
        channels: 1,
        sample_rate: WHISPER_SAMPLE_RATE,
        bits_per_sample: 16,
        sample_format: SampleFormat::Int,
    };

    let mut writer = WavWriter::create(path, spec)?;
    for &s in samples {
        let clamped = s.clamp(-1.0, 1.0);
        let pcm_i16 = (clamped * (i16::MAX as f32)) as i16;
        writer.write_sample(pcm_i16)?;
    }
    writer.finalize()?;
    Ok(())
}

fn main() -> Result<(), Box<dyn Error>> {
    // Cú pháp: cargo run -- [so_giay_thu] [ten_file_wav]
    let record_secs: u64 = env::args()
        .nth(1)
        .map(|s| s.parse())
        .transpose()?
        .unwrap_or(4);
    let out_wav = env::args()
        .nth(2)
        .unwrap_or_else(|| "recorded.wav".to_string());

    let host = cpal::default_host(); // Khởi tạo host âm thanh mặc định của hệ điều hành (WASAPI trên Windows)

    // 1. Liệt kê toàn bộ thiết bị thu âm (micro) hiện có trên máy
    let mut input_devices = host.input_devices()?;
    let mut all_devices = Vec::new();
    while let Some(dev) = input_devices.next() {
        let name = dev.name().unwrap_or_else(|_| "Unknown Mic".to_string());
        all_devices.push((name, dev));
    }

    if all_devices.is_empty() {
        return Err("Khong tim thay thiet bi thu am (Micro) nao tren may tinh!".into());
    }

    println!("[AUDIO] Danh sach Micro phat hien duoc:");
    for (idx, (name, _)) in all_devices.iter().enumerate() {
        println!("  [{}] {}", idx, name);
    }

    let default_device = host
        .default_input_device()
        .ok_or("Khong lay duoc Micro mac dinh")?;
    let default_name = default_device
        .name()
        .unwrap_or_else(|_| "Default Mic".to_string());

    // 2. Lấy cấu hình định dạng mặc định của micro mặc định
    let supported_cfg = default_device.default_input_config()?;
    let src_rate = supported_cfg.sample_rate().0;
    let channels = supported_cfg.channels();
    let sample_format = supported_cfg.sample_format();

    println!(
        "\n[AUDIO] Dang dung Micro mac dinh: {default_name} ({src_rate} Hz, {channels} ch, {:?})",
        sample_format
    );
    println!("[AUDIO] Bat dau thu am trong {record_secs} giay... Hay noi ro len micro!");

    // 3. Khởi tạo bộ đệm chia sẻ an toàn đa luồng để gom dữ liệu mẫu âm thanh từ callback
    let samples_buf = Arc::new(Mutex::new(Vec::<f32>::new()));
    let buf_clone = Arc::clone(&samples_buf);

    let err_fn = |err| eprintln!("[AUDIO ERROR] Loi luong thu am: {err}");

    let stream = match sample_format {
        cpal::SampleFormat::F32 => default_device.build_input_stream(
            &supported_cfg.into(),
            move |data: &[f32], _| {
                if let Ok(mut guard) = buf_clone.lock() {
                    guard.extend_from_slice(data);
                }
            },
            err_fn,
            None,
        )?,
        cpal::SampleFormat::I16 => default_device.build_input_stream(
            &supported_cfg.into(),
            move |data: &[i16], _| {
                if let Ok(mut guard) = buf_clone.lock() {
                    guard.extend(data.iter().map(|&v| (v as f32) / (i16::MAX as f32)));
                }
            },
            err_fn,
            None,
        )?,
        cpal::SampleFormat::U16 => default_device.build_input_stream(
            &supported_cfg.into(),
            move |data: &[u16], _| {
                if let Ok(mut guard) = buf_clone.lock() {
                    guard.extend(
                        data.iter()
                            .map(|&v| ((v as f32) / (u16::MAX as f32)) * 2.0 - 1.0),
                    );
                }
            },
            err_fn,
            None,
        )?,
        other => return Err(format!("Dinh dang sample khong ho tro: {other:?}").into()),
    };

    // 4. Bắt đầu thu âm, chờ đủ `record_secs` giây rồi dừng luồng
    stream.play()?;
    thread::sleep(Duration::from_secs(record_secs));
    drop(stream);

    let raw_samples = {
        let guard = samples_buf.lock().unwrap();
        guard.clone()
    };

    // Tính biên độ RMS để kiểm tra micro có bắt được âm thanh hay bị mute/im lặng hoàn toàn
    let rms = if raw_samples.is_empty() {
        0.0
    } else {
        let sum_sq: f32 = raw_samples.iter().map(|s| s * s).sum();
        (sum_sq / (raw_samples.len() as f32)).sqrt()
    };

    let mono_16k = resample_to_16k_mono(&raw_samples, src_rate, channels);
    save_wav_16k_mono(&out_wav, &mono_16k)?;

    println!(
        "\n[DONE] Da thu {} mau goc -> {} mau mono 16kHz",
        raw_samples.len(),
        mono_16k.len()
    );
    println!("[LEVEL] Bien do RMS: {rms:.5} (neu < 0.001, hay kiem tra Micro chua bi tat/mute)");
    println!("[SAVED] Da ghi file WAV -> {out_wav}");

    Ok(())
}

// 4. Chạy và kiểm tra
// # Thu âm 4 giây từ Micro mặc định và lưu ra recorded.wav
// cargo run -- 4 recorded.wav
// Terminal sẽ liệt kê danh sách Micro trên PC, thu 4 giây, in mức biên độ RMS và tạo ra file recorded.wav chuẩn 16kHz mono.

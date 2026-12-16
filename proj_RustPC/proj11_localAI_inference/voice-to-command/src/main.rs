// Sang Bước 2 của voice-to-command: tích hợp whisper-rs để nạp mô hình Whisper .bin chạy suy luận chuyển giọng nói thành văn bản (STT) hoàn toàn offline trên PC từ file recorded.wav (chuẩn 16kHz mono đã tạo ở Bước 1).
// Lưu ý trên Windows: whisper-rs biên dịch mã nguồn C/C++ của whisper.cpp thông qua cmake và trình biên dịch C++ (MSVC hoặc LLVM/Clang). Nếu môi trường của bạn chưa có cmake hoặc trình biên dịch C++ phù hợp, cargo build sẽ báo thiếu công cụ build — bạn cứ chạy thử và báo lỗi nếu có để mình chỉnh sang hướng dẫn hoặc cài đặt nhanh nhất.

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use hound::{SampleFormat, WavReader, WavSpec, WavWriter};
use std::env;
use std::error::Error;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters}; // [M] API nạp model và chạy nhận diện giọng nói Whisper

const WHISPER_SAMPLE_RATE: u32 = 16_000;

fn resample_to_16k_mono(input: &[f32], src_rate: u32, channels: u16) -> Vec<f32> {
    let ch = (channels.max(1)) as usize;
    if input.is_empty() {
        return Vec::new();
    }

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

// [M] Đọc file WAV và chuẩn hóa về mảng f32 mono 16kHz đúng chuẩn đầu vào của Whisper
fn load_wav_for_whisper(path: &str) -> Result<Vec<f32>, Box<dyn Error>> {
    let mut reader = WavReader::open(path)?;
    let spec = reader.spec();
    let channels = spec.channels.max(1) as usize;
    let src_rate = spec.sample_rate;

    let raw_f32: Vec<f32> = match spec.sample_format {
        SampleFormat::Float => reader.samples::<f32>().collect::<Result<Vec<f32>, _>>()?,
        SampleFormat::Int => {
            let max_val = ((1_i64 << (spec.bits_per_sample - 1)) - 1).max(1) as f32;
            reader
                .samples::<i32>()
                .map(|res| res.map(|v| (v as f32) / max_val))
                .collect::<Result<Vec<f32>, _>>()?
        }
    };

    Ok(resample_to_16k_mono(&raw_f32, src_rate, channels as u16))
}

// [M] Chạy suy luận Whisper offline trên mảng mẫu audio 16kHz mono và trả về chuỗi văn bản nhận dạng
fn transcribe_audio(
    model_path: &str,
    audio_16k: &[f32],
    lang: Option<&str>,
) -> Result<String, Box<dyn Error>> {
    if !Path::new(model_path).exists() {
        return Err(format!(
            "Khong tim thay file model Whisper '{model_path}'. Hay tai ggml-base.bin truoc!"
        )
        .into());
    }

    let t_load = Instant::now();
    // Khởi tạo ngữ cảnh Whisper từ file mô hình .bin (chạy hoàn toàn cục bộ)
    let ctx = WhisperContext::new_with_params(model_path, WhisperContextParameters::default())
        .map_err(|e| format!("Loi khoi tao WhisperContext tu '{model_path}': {e}"))?;
    println!(
        "[WHISPER] Da nap model '{model_path}' trong {:.1} ms",
        t_load.elapsed().as_secs_f64() * 1000.0
    );

    let mut state = ctx
        .create_state()
        .map_err(|e| format!("Loi tao state suy luan Whisper: {e}"))?;

    // Cấu hình chiến lược giải mã (Greedy) và số luồng CPU
    let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
    let n_threads = std::thread::available_parallelism()
        .map(|n| n.get().min(8) as i32)
        .unwrap_or(4);
    params.set_n_threads(n_threads);
    params.set_print_special(false);
    params.set_print_progress(false);
    params.set_print_realtime(false);
    params.set_print_timestamps(false);

    if let Some(code) = lang {
        params.set_language(Some(code)); // Ví dụ: Some("en") hoặc Some("vi")
    }

    let t_run = Instant::now();
    state
        .full(params, audio_16k)
        .map_err(|e| format!("Loi khi chay state.full(): {e}"))?;

    let num_segments = state
        .full_n_segments()
        .map_err(|e| format!("Loi lay so segment: {e}"))?;

    let mut transcript = String::new();
    for seg_idx in 0..num_segments {
        if let Ok(seg_text) = state.full_get_segment_text(seg_idx) {
            transcript.push_str(seg_text.trim());
            transcript.push(' ');
        }
    }

    println!(
        "[WHISPER] Nhan dien xong ({} doan) trong {:.2}s ({n_threads} luong CPU)",
        num_segments,
        t_run.elapsed().as_secs_f64()
    );

    Ok(transcript.trim().to_string())
}

fn main() -> Result<(), Box<dyn Error>> {
    // Cú pháp hỗ trợ:
    // 1) cargo run --release -- transcribe recorded.wav ggml-base.bin [en|vi]
    // 2) cargo run --release -- <so_giay_thu> [ten_file_wav] [ggml-base.bin] [en|vi]
    let first_arg = env::args().nth(1).unwrap_or_else(|| "4".to_string());

    if first_arg == "transcribe" {
        let wav_path = env::args()
            .nth(2)
            .unwrap_or_else(|| "recorded.wav".to_string());
        let model_path = env::args()
            .nth(3)
            .unwrap_or_else(|| "ggml-base.bin".to_string());
        let lang = env::args().nth(4);

        let audio_16k = load_wav_for_whisper(&wav_path)?;
        let text = transcribe_audio(&model_path, &audio_16k, lang.as_deref())?;
        println!("\n[TRANSCRIPT] \"{text}\"");
        return Ok(());
    }

    let record_secs: u64 = first_arg.parse()?;
    let out_wav = env::args()
        .nth(2)
        .unwrap_or_else(|| "recorded.wav".to_string());
    let model_path = env::args().nth(3);
    let lang = env::args().nth(4);

    let host = cpal::default_host();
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

    let supported_cfg = default_device.default_input_config()?;
    let src_rate = supported_cfg.sample_rate().0;
    let channels = supported_cfg.channels();
    let sample_format = supported_cfg.sample_format();

    println!(
        "\n[AUDIO] Dang dung Micro mac dinh: {default_name} ({src_rate} Hz, {channels} ch, {:?})",
        sample_format
    );
    println!("[AUDIO] Bat dau thu am trong {record_secs} giay... Hay noi ro len micro!");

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

    stream.play()?;
    thread::sleep(Duration::from_secs(record_secs));
    drop(stream);

    let raw_samples = {
        let guard = samples_buf.lock().unwrap();
        guard.clone()
    };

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
    println!("[LEVEL] Bien do RMS: {rms:.5}");
    println!("[SAVED] Da ghi file WAV -> {out_wav}");

    // [M] Nếu truyền kèm đường dẫn file model .bin thì tự động chạy Whisper nhận diện ngay sau khi thu xong
    if let Some(m_path) = model_path {
        let text = transcribe_audio(&m_path, &mono_16k, lang.as_deref())?;
        println!("\n[TRANSCRIPT] \"{text}\"");
    }

    Ok(())
}

// 3. Tải mô hình ggml-base.bin (~142 MB) và chạy thử
// # Tải mô hình Whisper base GGML về thư mục dự án (nếu chưa có)
// if (-not (Test-Path "ggml-base.bin")) {
//     curl.exe -L -o ggml-base.bin "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-base.bin"
// }

// # Thu 4 giây và nhận diện ngay bằng Whisper (chỉ định ngôn ngữ en hoặc vi)
// cargo run --release -- 4 recorded.wav ggml-base.bin en

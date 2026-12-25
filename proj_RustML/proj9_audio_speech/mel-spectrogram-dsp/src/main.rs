use hound::{SampleFormat, WavSpec, WavWriter};
use rustfft::num_complex::Complex;
use rustfft::FftPlanner;
use std::f32::consts::PI;
use std::path::Path;
use std::time::Instant;

// =========================================================================
// PHẦN 1: CHUYỂN ĐỔI HZ <-> MEL & BỘ LỌC TAM GIÁC MEL
// =========================================================================
fn hz_to_mel(hz: f32) -> f32 {
    2595.0 * (1.0 + hz / 700.0).log10()
}

fn mel_to_hz(mel: f32) -> f32 {
    700.0 * (10.0_f32.powf(mel / 2595.0) - 1.0)
}

fn build_mel_filterbank(
    sample_rate: f32,
    n_fft: usize,
    n_mels: usize,
    f_min: f32,
    f_max: f32,
) -> Vec<Vec<f32>> {
    let n_freqs = n_fft / 2 + 1;
    let mel_min = hz_to_mel(f_min);
    let mel_max = hz_to_mel(f_max);

    // n_mels + 2 điểm mốc trên thang Mel -> đổi về Hz -> quy đổi sang chỉ số bin FFT
    let mut fft_bins = Vec::with_capacity(n_mels + 2);
    for i in 0..(n_mels + 2) {
        let mel = mel_min + (mel_max - mel_min) * (i as f32) / ((n_mels + 1) as f32);
        let hz = mel_to_hz(mel);
        let bin = ((n_fft as f32 + 1.0) * hz / sample_rate).floor() as usize;
        fft_bins.push(bin.min(n_freqs - 1));
    }

    let mut filters = vec![vec![0.0f32; n_freqs]; n_mels];
    for m in 0..n_mels {
        let left = fft_bins[m];
        let center = fft_bins[m + 1];
        let right = fft_bins[m + 2];

        if center > left {
            for k in left..center {
                filters[m][k] = (k - left) as f32 / (center - left) as f32;
            }
        }
        if right > center {
            for k in center..=right.min(n_freqs - 1) {
                filters[m][k] = (right - k) as f32 / (right - center) as f32;
            }
        }
    }
    filters
}

// =========================================================================
// PHẦN 2: CỬA SỔ HANN & TÍNH LOG-MEL SPECTROGRAM
// =========================================================================
fn hann_window(len: usize) -> Vec<f32> {
    (0..len)
        .map(|n| 0.5 * (1.0 - (2.0 * PI * n as f32 / len as f32).cos()))
        .collect()
}

pub struct MelConfig {
    pub sample_rate: u32,
    pub n_fft: usize,
    pub hop_length: usize,
    pub n_mels: usize,
    pub f_min: f32,
    pub f_max: f32,
}

impl Default for MelConfig {
    fn default() -> Self {
        Self {
            sample_rate: 16_000,
            n_fft: 512,
            hop_length: 160, // 10 ms ở 16 kHz
            n_mels: 80,
            f_min: 0.0,
            f_max: 8_000.0,
        }
    }
}

fn compute_log_mel(samples: &[f32], cfg: &MelConfig) -> Vec<Vec<f32>> {
    let window = hann_window(cfg.n_fft);
    let filterbank = build_mel_filterbank(
        cfg.sample_rate as f32,
        cfg.n_fft,
        cfg.n_mels,
        cfg.f_min,
        cfg.f_max,
    );

    let mut planner = FftPlanner::<f32>::new();
    let fft = planner.plan_fft_forward(cfg.n_fft);

    let n_freqs = cfg.n_fft / 2 + 1;
    let mut frames = Vec::new();
    let mut buffer = vec![Complex::new(0.0f32, 0.0f32); cfg.n_fft];

    let mut start = 0usize;
    while start + cfg.n_fft <= samples.len() {
        for i in 0..cfg.n_fft {
            buffer[i] = Complex::new(samples[start + i] * window[i], 0.0);
        }
        fft.process(&mut buffer);

        // Power spectrum: |X[k]|^2
        let power: Vec<f32> = (0..n_freqs).map(|k| buffer[k].norm_sqr()).collect();

        // Chiếu qua bộ lọc Mel + Log10
        let mut mel_frame = Vec::with_capacity(cfg.n_mels);
        for m in 0..cfg.n_mels {
            let energy: f32 = filterbank[m]
                .iter()
                .zip(power.iter())
                .map(|(w, p)| w * p)
                .sum();
            mel_frame.push(energy.max(1e-10).log10());
        }
        frames.push(mel_frame);
        start += cfg.hop_length;
    }

    frames
}

// =========================================================================
// PHẦN 3: TẠO FILE WAV MẪU (CHIRP 220Hz -> 3500Hz) ĐỂ KIỂM CHỨNG NGAY
// =========================================================================
fn create_sample_chirp_wav(path: &str, sample_rate: u32, duration_sec: f32) -> hound::Result<()> {
    let spec = WavSpec {
        channels: 1,
        sample_rate,
        bits_per_sample: 16,
        sample_format: SampleFormat::Int,
    };
    let mut writer = WavWriter::create(path, spec)?;
    let total_samples = (sample_rate as f32 * duration_sec) as usize;

    let mut phase = 0.0f32;
    for i in 0..total_samples {
        let t = i as f32 / sample_rate as f32;
        let freq = 220.0 + (3500.0 - 220.0) * (t / duration_sec);
        phase += 2.0 * PI * freq / sample_rate as f32;
        let amp = (phase.sin() * 0.7 * i16::MAX as f32) as i16;
        writer.write_sample(amp)?;
    }
    writer.finalize()?;
    Ok(())
}

fn load_wav_mono_f32(path: &str) -> Result<(Vec<f32>, u32), Box<dyn std::error::Error>> {
    let mut reader = hound::WavReader::open(path)?;
    let spec = reader.spec();
    let channels = spec.channels.max(1) as usize;

    let raw: Vec<f32> = match spec.sample_format {
        SampleFormat::Int => {
            let scale = (1i64 << (spec.bits_per_sample - 1)) as f32;
            reader
                .samples::<i32>()
                .map(|s| s.map(|v| v as f32 / scale))
                .collect::<std::result::Result<Vec<_>, _>>()?
        }
        SampleFormat::Float => reader
            .samples::<f32>()
            .collect::<std::result::Result<Vec<_>, _>>()?,
    };

    let mono: Vec<f32> = raw
        .chunks(channels)
        .map(|ch| ch.iter().sum::<f32>() / ch.len() as f32)
        .collect();
    Ok((mono, spec.sample_rate))
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let wav_path = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "chirp_sample.wav".to_string());

    if wav_path == "chirp_sample.wav" && !Path::new(&wav_path).exists() {
        create_sample_chirp_wav(&wav_path, 16_000, 1.2)?;
    }

    println!("================ MEL-SPECTROGRAM-DSP (STEP 1) ================");
    let (samples, sr) = load_wav_mono_f32(&wav_path)?;
    let mut cfg = MelConfig::default();
    cfg.sample_rate = sr;

    let t0 = Instant::now();
    let mel = compute_log_mel(&samples, &cfg);
    let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;

    let n_frames = mel.len();
    let n_mels = mel.first().map(|r| r.len()).unwrap_or(0);
    let (min_v, max_v) = mel
        .iter()
        .flatten()
        .fold((f32::INFINITY, f32::NEG_INFINITY), |(mn, mx), &v| {
            (mn.min(v), mx.max(v))
        });

    println!(
        "[WAV] {} samples ({} Hz) -> Log-Mel [{n_frames} frames x {n_mels} mels] trong {:.2} ms",
        samples.len(),
        sr,
        elapsed_ms
    );
    println!("[RANGE] min = {min_v:.2} | max = {max_v:.2}");

    // Bản đồ nhiệt rút gọn (lấy mẫu 16 dải Mel x 48 khung thời gian)
    let glyphs = [' ', '.', ':', '-', '=', '+', '*', '#', '%', '@'];
    println!("\n[PREVIEW HEATMAP - Tần số thấp ở dưới, cao ở trên]");
    for m in (0..n_mels).step_by((n_mels / 16).max(1)).rev() {
        print!("mel {:>2} | ", m);
        let step_t = (n_frames / 48).max(1);
        for t in (0..n_frames).step_by(step_t) {
            let norm = ((mel[t][m] - min_v) / (max_v - min_v).max(1e-6)).clamp(0.0, 0.999);
            let idx = (norm * glyphs.len() as f32) as usize;
            print!("{}", glyphs[idx]);
        }
        println!();
    }
    println!("================================================================");
    Ok(())
}

// 4. Chạy và kiểm chứng trên PowerShell
// cargo run --release

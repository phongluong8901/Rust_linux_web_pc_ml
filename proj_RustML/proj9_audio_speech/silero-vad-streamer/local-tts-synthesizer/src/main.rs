use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use hound::{SampleFormat, WavSpec, WavWriter};
use ort::session::Session;
use ort::value::TensorRef;
use std::error::Error;
use std::f32::consts::PI;
use std::io::{self, Write};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

// =========================================================================
// PHẦN 1: CHUYỂN VĂN BẢN THÀNH ID ĐẦU VÀO (PHONEME / CHAR FALLBACK)
// =========================================================================
fn text_to_token_ids(text: &str) -> Vec<i64> {
    let mut ids = Vec::with_capacity(text.len() + 2);
    ids.push(1); // BOS
    for ch in text.to_lowercase().chars() {
        let code = (ch as u32 % 128) as i64 + 2;
        ids.push(code);
    }
    ids.push(2); // EOS
    ids
}

// =========================================================================
// PHẦN 2: BỘ TỔNG HỢP TTS (ORT NẾU CÓ MODEL, FALLBACK HARMONIC NẾU CHƯA CÓ)
// =========================================================================
struct TtsEngine {
    session: Option<Session>,
    sample_rate: u32,
}

impl TtsEngine {
    fn new(model_path: &str, sample_rate: u32) -> Result<Self, Box<dyn Error>> {
        let session = if Path::new(model_path).exists() {
            let env = ort::init().build()?;
            Some(Session::builder(&env)?.commit_from_file(model_path)?)
        } else {
            None
        };
        Ok(Self {
            session,
            sample_rate,
        })
    }

    fn synthesize(&mut self, text: &str) -> Result<Vec<f32>, Box<dyn Error>> {
        let ids = text_to_token_ids(text);

        if let Some(sess) = self.session.as_mut() {
            let input_ref = TensorRef::from_array_view(([1usize, ids.len()], ids.as_slice()))?;
            let outputs = sess.run(ort::inputs!["input" => input_ref])?;
            let (_, audio_slice) = outputs[0].try_extract_tensor::<f32>()?;
            return Ok(audio_slice.to_vec());
        }

        // Fallback offline: tổng hợp chuỗi âm hài theo nhịp âm tiết để test loa & file WAV
        let syllables = text.split_whitespace().count().max(1);
        let dur_per_syl = 0.14f32;
        let total_samples = (self.sample_rate as f32 * syllables as f32 * dur_per_syl) as usize;
        let mut samples = Vec::with_capacity(total_samples);

        let mut phase = 0.0f32;
        for i in 0..total_samples {
            let t = i as f32 / self.sample_rate as f32;
            let syl_idx = (t / dur_per_syl) as usize;
            let local_t = (t % dur_per_syl) / dur_per_syl;

            // Envelope ADSR gọn để tránh tiếng "click" giữa các âm tiết
            let env = if local_t < 0.1 {
                local_t / 0.1
            } else if local_t > 0.85 {
                ((1.0 - local_t) / 0.15).max(0.0)
            } else {
                1.0
            };

            let f0 = 135.0 + ((syl_idx * 19) % 55) as f32;
            phase += 2.0 * PI * f0 / self.sample_rate as f32;
            let wave = 0.55 * phase.sin() + 0.25 * (2.0 * phase).sin() + 0.12 * (3.0 * phase).sin();
            samples.push((wave * env * 0.35).clamp(-1.0, 1.0));
        }

        Ok(samples)
    }
}

// =========================================================================
// PHẦN 3: GHI WAV & PHÁT TRỰC TIẾP RA LOA QUA CPAL
// =========================================================================
fn save_wav(path: &str, samples: &[f32], sample_rate: u32) -> hound::Result<()> {
    let spec = WavSpec {
        channels: 1,
        sample_rate,
        bits_per_sample: 16,
        sample_format: SampleFormat::Int,
    };
    let mut writer = WavWriter::create(path, spec)?;
    for &s in samples {
        let val = (s.clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
        writer.write_sample(val)?;
    }
    writer.finalize()?;
    Ok(())
}

fn play_samples_cpal(samples: &[f32], sample_rate: u32) -> Result<(), Box<dyn Error>> {
    let host = cpal::default_host();
    let Some(device) = host.default_output_device() else {
        println!("[WARN] Khong tim thay thiet bi loa mac dinh; bo qua phat truc tiep.");
        return Ok(());
    };

    let supported = device.default_output_config()?;
    let channels = supported.channels() as usize;
    let out_rate = supported.sample_rate().0;

    // Resample đơn giản theo tỷ lệ nếu loa không chạy đúng sample_rate của model
    let ratio = sample_rate as f32 / out_rate as f32;
    let resampled: Vec<f32> = if (ratio - 1.0).abs() < 1e-3 {
        samples.to_vec()
    } else {
        let out_len = (samples.len() as f32 / ratio).max(1.0) as usize;
        (0..out_len)
            .map(|i| {
                let src_idx = ((i as f32 * ratio) as usize).min(samples.len() - 1);
                samples[src_idx]
            })
            .collect()
    };

    let queue = Arc::new(Mutex::new((resampled, 0usize)));
    let queue_cb = Arc::clone(&queue);

    let config = cpal::StreamConfig {
        channels: channels as u16,
        sample_rate: cpal::SampleRate(out_rate),
        buffer_size: cpal::BufferSize::Default,
    };

    let stream = device.build_output_stream(
        &config,
        move |data: &mut [f32], _| {
            let mut guard = match queue_cb.lock() {
                Ok(g) => g,
                Err(_) => return,
            };
            let (ref buf, ref mut cursor) = *guard;
            for frame in data.chunks_mut(channels) {
                let sample = if *cursor < buf.len() {
                    let s = buf[*cursor];
                    *cursor += 1;
                    s
                } else {
                    0.0
                };
                for ch in frame.iter_mut() {
                    *ch = sample;
                }
            }
        },
        |err| eprintln!("[CPAL OUT ERR] {err}"),
        None,
    )?;

    stream.play()?;
    let dur_ms = (queue.lock().unwrap().0.len() as f64 / out_rate as f64 * 1000.0) as u64 + 120;
    thread::sleep(Duration::from_millis(dur_ms.min(10_000)));
    Ok(())
}

fn main() -> Result<(), Box<dyn Error>> {
    let model_path = "tts_model.onnx";
    let sample_rate = 22_050u32;

    println!("================ LOCAL-TTS-SYNTHESIZER ================");
    println!(
        "Mode: {}",
        if Path::new(model_path).exists() {
            "ONNX (tts_model.onnx)"
        } else {
            "Harmonic Fallback (dat tts_model.onnx de bat Piper/Kokoro)"
        }
    );

    let mut engine = TtsEngine::new(model_path, sample_rate)?;
    let text = std::env::args().skip(1).collect::<Vec<_>>().join(" ");
    let prompt = if text.trim().is_empty() {
        "Rust audio pipeline ready for offline synthesis".to_string()
    } else {
        text
    };

    let t0 = Instant::now();
    let audio = engine.synthesize(&prompt)?;
    let synth_ms = t0.elapsed().as_secs_f64() * 1000.0;

    let out_wav = "tts_output.wav";
    save_wav(out_wav, &audio, sample_rate)?;
    println!(
        "[SYNTH] \"{prompt}\" -> {} samples ({:.2}s) | {:.2} ms | Saved '{out_wav}'",
        audio.len(),
        audio.len() as f32 / sample_rate as f32,
        synth_ms
    );

    print!("[PLAY] Dang phat ra loa...");
    io::stdout().flush()?;
    play_samples_cpal(&audio, sample_rate)?;
    println!(" xong.");
    println!("=========================================================");
    Ok(())
}

// 3. Chạy và kiểm chứng
// cargo run --release -- "Xin chao Rust TTS offline"

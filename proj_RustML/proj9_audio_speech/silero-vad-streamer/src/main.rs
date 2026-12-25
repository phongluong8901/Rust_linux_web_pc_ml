use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use hound::{SampleFormat, WavSpec, WavWriter};
use ort::session::Session;
use ort::value::TensorRef;
use std::error::Error;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

// =========================================================================
// PHẦN 1: BỘ ĐẾM TRẠNG THÁI VAD & CẮT ĐOẠN GIỌNG NÓI (HYSTERESIS + HANGOVER)
// =========================================================================
pub struct VadSegmenter {
    pub threshold: f32,
    pub hangover_frames: usize,
    pub min_speech_frames: usize,
    in_speech: bool,
    silence_run: usize,
    speech_run: usize,
    buffer: Vec<f32>,
    segment_idx: usize,
}

impl VadSegmenter {
    pub fn new(threshold: f32, hangover_frames: usize, min_speech_frames: usize) -> Self {
        Self {
            threshold,
            hangover_frames,
            min_speech_frames,
            in_speech: false,
            silence_run: 0,
            speech_run: 0,
            buffer: Vec::new(),
            segment_idx: 0,
        }
    }

    // Trả về `Some((segment_id, samples))` khi 1 câu nói kết thúc và được cắt gọn
    pub fn push_frame(&mut self, frame: &[f32], prob: f32) -> Option<(usize, Vec<f32>)> {
        if prob >= self.threshold {
            self.silence_run = 0;
            self.speech_run += 1;
            if !self.in_speech && self.speech_run >= self.min_speech_frames {
                self.in_speech = true;
            }
            if self.in_speech {
                self.buffer.extend_from_slice(frame);
            }
            None
        } else if self.in_speech {
            self.buffer.extend_from_slice(frame);
            self.silence_run += 1;
            if self.silence_run >= self.hangover_frames {
                let seg = std::mem::take(&mut self.buffer);
                self.in_speech = false;
                self.silence_run = 0;
                self.speech_run = 0;
                self.segment_idx += 1;
                Some((self.segment_idx, seg))
            } else {
                None
            }
        } else {
            self.speech_run = 0;
            None
        }
    }
}

// =========================================================================
// PHẦN 2: BỘ SUY LUẬN SILERO VAD (ORT NẾU CÓ MODEL, FALLBACK RMS NẾU CHƯA CÓ)
// =========================================================================
struct SileroDetector {
    session: Option<Session>,
    state: Vec<f32>, // [2, 1, 128]
    sr_i64: [i64; 1],
}

impl SileroDetector {
    fn new(model_path: &str) -> Result<Self, Box<dyn Error>> {
        let session = if Path::new(model_path).exists() {
            let env = ort::init().build()?;
            Some(Session::builder(&env)?.commit_from_file(model_path)?)
        } else {
            None
        };
        Ok(Self {
            session,
            state: vec![0.0f32; 2 * 1 * 128],
            sr_i64: [16_000],
        })
    }

    fn predict_prob(&mut self, frame: &[f32]) -> Result<f32, Box<dyn Error>> {
        if let Some(sess) = self.session.as_mut() {
            let audio_ref = TensorRef::from_array_view(([1usize, frame.len()], frame))?;
            let state_ref =
                TensorRef::from_array_view(([2usize, 1usize, 128usize], self.state.as_slice()))?;
            let sr_ref = TensorRef::from_array_view(([1usize], self.sr_i64.as_slice()))?;

            let outputs = sess.run(ort::inputs![
                "input" => audio_ref,
                "state" => state_ref,
                "sr" => sr_ref
            ])?;
            let (_, prob_data) = outputs[0].try_extract_tensor::<f32>()?;
            if outputs.len() > 1 {
                if let Ok((_, next_state)) = outputs[1].try_extract_tensor::<f32>() {
                    if next_state.len() == self.state.len() {
                        self.state.copy_from_slice(next_state);
                    }
                }
            }
            Ok(prob_data.first().copied().unwrap_or(0.0))
        } else {
            // Fallback năng lượng RMS (dùng khi chưa có `silero_vad.onnx`)
            let rms =
                (frame.iter().map(|&x| x * x).sum::<f32>() / frame.len().max(1) as f32).sqrt();
            Ok((rms * 14.0).clamp(0.0, 1.0))
        }
    }
}

fn save_segment_wav(path: &str, samples: &[f32], sample_rate: u32) -> hound::Result<()> {
    let spec = WavSpec {
        channels: 1,
        sample_rate,
        bits_per_sample: 16,
        sample_format: SampleFormat::Int,
    };
    let mut writer = WavWriter::create(path, spec)?;
    for &s in samples {
        let clamped = (s.clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
        writer.write_sample(clamped)?;
    }
    writer.finalize()?;
    Ok(())
}

fn main() -> Result<(), Box<dyn Error>> {
    let model_path = "silero_vad.onnx";
    let frame_size = 512usize; // 32 ms @ 16 kHz
    let sample_rate = 16_000u32;

    println!("================ SILERO-VAD-STREAMER ================");
    println!(
        "Mode: {}",
        if Path::new(model_path).exists() {
            "ONNX (silero_vad.onnx)"
        } else {
            "RMS Fallback (dat silero_vad.onnx de bat ONNX)"
        }
    );

    let host = cpal::default_host();
    let Some(device) = host.default_input_device() else {
        eprintln!("[WARN] Khong tim thay thiet bi micro mac dinh.");
        return Ok(());
    };

    let ring = Arc::new(Mutex::new(Vec::<f32>::new()));
    let ring_writer = Arc::clone(&ring);

    let config = cpal::StreamConfig {
        channels: 1,
        sample_rate: cpal::SampleRate(sample_rate),
        buffer_size: cpal::BufferSize::Default,
    };

    let stream = device.build_input_stream(
        &config,
        move |data: &[f32], _| {
            if let Ok(mut buf) = ring_writer.lock() {
                buf.extend_from_slice(data);
            }
        },
        |err| eprintln!("[CPAL ERR] {err}"),
        None,
    )?;

    stream.play()?;
    println!("[LIVE] Dang nghe micro 10s (Ctrl+C de dung)...");

    let mut detector = SileroDetector::new(model_path)?;
    let mut segmenter = VadSegmenter::new(0.55, 12, 3);
    let mut pending = Vec::<f32>::new();

    for _ in 0..100 {
        thread::sleep(Duration::from_millis(100));
        if let Ok(mut buf) = ring.lock() {
            pending.append(&mut *buf);
        }
        while pending.len() >= frame_size {
            let frame: Vec<f32> = pending.drain(..frame_size).collect();
            let prob = detector.predict_prob(&frame)?;
            if let Some((seg_id, seg_samples)) = segmenter.push_frame(&frame, prob) {
                let filename = format!("speech_seg_{seg_id}.wav");
                save_segment_wav(&filename, &seg_samples, sample_rate)?;
                println!(
                    "[CUT] Da luu {filename} ({:.2}s)",
                    seg_samples.len() as f32 / sample_rate as f32
                );
            }
        }
    }

    println!("=====================================================");
    Ok(())
}

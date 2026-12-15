// Sang Bước 3 (bước cuối của mic-meter): thêm phím R để ghi âm trực tiếp ra file .wav (hound) và phím Tab để chuyển đổi micro ngay trong TUI mà không cần tắt chương trình.

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::SampleFormat;
use crossterm::{
    event::{self, Event, KeyCode},
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
};
use hound::{SampleFormat as WavSampleFormat, WavSpec, WavWriter}; // [M] Tạo và ghi file .wav
use ratatui::{
    backend::CrosstermBackend,
    layout::{Constraint, Direction, Layout},
    style::{Color, Modifier, Style},
    widgets::{Block, Borders, Gauge, Paragraph, Sparkline},
    Terminal,
};
use std::collections::VecDeque;
use std::fs::{self, File}; // [M] Tạo thư mục recordings/ và mở file .wav
use std::io::{self, BufWriter}; // [M] Bộ đệm ghi file .wav mượt, không nghẽn luồng audio
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const HISTORY_LEN: usize = 80;
const RECORD_DIR: &str = "recordings"; // [M] Thư mục lưu file ghi âm .wav

type SharedWavWriter = Arc<Mutex<Option<WavWriter<BufWriter<File>>>>>; // [M]

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn calc_rms(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum_sq: f32 = samples.iter().map(|&s| s * s).sum();
    (sum_sq / samples.len() as f32).sqrt()
}

fn rms_to_db(rms: f32) -> f32 {
    if rms <= 1e-6 {
        -60.0
    } else {
        (20.0 * rms.log10()).clamp(-60.0, 0.0)
    }
}

fn db_to_color(db: f32) -> Color {
    if db >= -6.0 {
        Color::Red
    } else if db >= -18.0 {
        Color::Yellow
    } else {
        Color::Green
    }
}

// [M] Đẩy mẫu âm thanh chuẩn hóa [-1.0, 1.0] vào file .wav (16-bit PCM) nếu đang ghi âm
fn write_wav_samples(writer_arc: &SharedWavWriter, samples: &[f32]) {
    if let Ok(mut guard) = writer_arc.lock() {
        if let Some(writer) = guard.as_mut() {
            for &s in samples {
                let sample_i16 = (s.clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
                let _ = writer.write_sample(sample_i16);
            }
        }
    }
}

// [M] Tách hàm khởi tạo luồng thu âm để dùng lại mỗi khi bấm Tab đổi micro
fn start_mic_stream(
    device: &cpal::Device,
    shared_rms: Arc<Mutex<f32>>,
    wav_writer: SharedWavWriter,
) -> Result<(cpal::Stream, String, WavSpec), Box<dyn std::error::Error>> {
    let config = device.default_input_config()?;
    let cfg_info = format!(
        "{} Hz | {} kenh | {:?}",
        config.sample_rate().0,
        config.channels(),
        config.sample_format()
    );

    let wav_spec = WavSpec {
        channels: config.channels(),
        sample_rate: config.sample_rate().0,
        bits_per_sample: 16,
        sample_format: WavSampleFormat::Int,
    };

    let err_fn = |err| eprintln!("[LOI AUDIO STREAM] {err}");

    let stream = match config.sample_format() {
        SampleFormat::F32 => device.build_input_stream(
            &config.into(),
            move |data: &[f32], _| {
                if let Ok(mut guard) = shared_rms.lock() {
                    *guard = calc_rms(data);
                }
                write_wav_samples(&wav_writer, data);
            },
            err_fn,
            None,
        )?,
        SampleFormat::I16 => device.build_input_stream(
            &config.into(),
            move |data: &[i16], _| {
                let norm: Vec<f32> = data.iter().map(|&s| s as f32 / 32768.0).collect();
                if let Ok(mut guard) = shared_rms.lock() {
                    *guard = calc_rms(&norm);
                }
                write_wav_samples(&wav_writer, &norm);
            },
            err_fn,
            None,
        )?,
        SampleFormat::U16 => device.build_input_stream(
            &config.into(),
            move |data: &[u16], _| {
                let norm: Vec<f32> = data
                    .iter()
                    .map(|&s| (s as f32 - 32768.0) / 32768.0)
                    .collect();
                if let Ok(mut guard) = shared_rms.lock() {
                    *guard = calc_rms(&norm);
                }
                write_wav_samples(&wav_writer, &norm);
            },
            err_fn,
            None,
        )?,
        other => return Err(format!("Khong ho tro dinh dang mau: {other:?}").into()),
    };

    stream.play()?;
    Ok((stream, cfg_info, wav_spec))
}

// [M] Dừng ghi âm và đóng header file .wav an toàn
fn stop_recording(wav_writer: &SharedWavWriter, rec_path: &mut Option<PathBuf>) -> Option<String> {
    let writer = wav_writer.lock().unwrap().take()?;
    let path_str = rec_path
        .take()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "recording.wav".into());
    match writer.finalize() {
        Ok(()) => Some(format!("Da luu file ghi am: {path_str}")),
        Err(e) => Some(format!("Loi dong file WAV: {e}")),
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let host = cpal::default_host();

    // [M] Lấy danh sách toàn bộ micro trên máy để hỗ trợ bấm Tab chuyển đổi
    let devices: Vec<cpal::Device> = host.input_devices()?.collect();
    if devices.is_empty() {
        return Err("Khong tim thay micro nao tren may!".into());
    }

    // Ưu tiên chọn vị trí của micro mặc định nếu tìm thấy
    let default_name = host
        .default_input_device()
        .and_then(|d| d.name().ok())
        .unwrap_or_default();
    let mut dev_idx = devices
        .iter()
        .position(|d| d.name().ok().as_deref() == Some(default_name.as_str()))
        .unwrap_or(0);

    let shared_rms = Arc::new(Mutex::new(0.0_f32));
    let wav_writer: SharedWavWriter = Arc::new(Mutex::new(None));

    // [M] Mở luồng thu âm cho micro ban đầu
    let (mut active_stream, mut cfg_info, mut wav_spec) = start_mic_stream(
        &devices[dev_idx],
        Arc::clone(&shared_rms),
        Arc::clone(&wav_writer),
    )?;
    let mut dev_name = devices[dev_idx]
        .name()
        .unwrap_or_else(|_| "Unknown Mic".into());

    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    let mut history: VecDeque<u64> = VecDeque::from(vec![0; HISTORY_LEN]);
    let mut peak_db: f32 = -60.0;
    let mut peak_time = Instant::now();
    let mut rec_start: Option<Instant> = None; // [M] Đếm thời lượng đang ghi âm
    let mut rec_path: Option<PathBuf> = None; // [M] Đường dẫn file .wav đang ghi
    let mut status_msg = "San sang (Bam R de ghi am .wav | Tab de doi micro)".to_string();

    loop {
        let rms = *shared_rms.lock().unwrap();
        let db = rms_to_db(rms);
        let level = ((db + 60.0) / 60.0).clamp(0.0, 1.0);
        let pct = (level * 100.0).round() as u64;

        if db >= peak_db {
            peak_db = db;
            peak_time = Instant::now();
        } else if peak_time.elapsed() > Duration::from_millis(1500) {
            peak_db = (peak_db - 1.5).max(db);
        }

        history.pop_front();
        history.push_back(pct);
        let spark_data: Vec<u64> = history.iter().copied().collect();

        // [M] Hiển thị trạng thái ghi âm [REC 00:05] trên thanh tiêu đề
        let rec_badge = match rec_start {
            Some(t) => format!("  |  [REC {:02}s]", t.elapsed().as_secs()),
            None => String::new(),
        };

        terminal.draw(|f| {
            let chunks = Layout::default()
                .direction(Direction::Vertical)
                .margin(1)
                .constraints([
                    Constraint::Length(3),
                    Constraint::Length(3),
                    Constraint::Min(6),
                    Constraint::Length(1),
                ])
                .split(f.area());

            let header_text = format!(
                "Mic [{}/{}]: {dev_name}  |  {cfg_info}{rec_badge}",
                dev_idx + 1,
                devices.len()
            );
            let header_style = if rec_start.is_some() {
                Style::default().fg(Color::Red).add_modifier(Modifier::BOLD)
            } else {
                Style::default()
            };
            let header = Paragraph::new(header_text).style(header_style).block(
                Block::default()
                    .borders(Borders::ALL)
                    .title(" mic-meter (RustPC) "),
            );
            f.render_widget(header, chunks[0]);

            let gauge_color = db_to_color(db);
            let gauge = Gauge::default()
                .block(Block::default().borders(Borders::ALL).title(" VU-Meter "))
                .gauge_style(
                    Style::default()
                        .fg(gauge_color)
                        .add_modifier(Modifier::BOLD),
                )
                .ratio(level as f64)
                .label(format!("{db:6.1} dB  |  Peak: {peak_db:6.1} dB"));
            f.render_widget(gauge, chunks[1]);

            let sparkline = Sparkline::default()
                .block(
                    Block::default()
                        .borders(Borders::ALL)
                        .title(" Song am thanh (Real-time) "),
                )
                .data(&spark_data)
                .max(100)
                .style(Style::default().fg(Color::Cyan));
            f.render_widget(sparkline, chunks[2]);

            let footer = Paragraph::new(format!(
                " [R] Ghi/Dung WAV | [Tab] Doi Mic | [q] Thoat  --  {status_msg} "
            ))
            .style(Style::default().fg(Color::DarkGray));
            f.render_widget(footer, chunks[3]);
        })?;

        if event::poll(Duration::from_millis(33))? {
            if let Event::Key(key) = event::read()? {
                match key.code {
                    KeyCode::Char('q') | KeyCode::Esc => break,
                    // [M] Phím R: Bật / Tắt ghi âm ra file .wav
                    KeyCode::Char('r') | KeyCode::Char('R') => {
                        if rec_start.is_some() {
                            if let Some(msg) = stop_recording(&wav_writer, &mut rec_path) {
                                status_msg = msg;
                            }
                            rec_start = None;
                        } else {
                            let _ = fs::create_dir_all(RECORD_DIR);
                            let path =
                                PathBuf::from(RECORD_DIR).join(format!("rec_{}.wav", now_secs()));
                            match WavWriter::create(&path, wav_spec) {
                                Ok(writer) => {
                                    *wav_writer.lock().unwrap() = Some(writer);
                                    status_msg = format!("Dang ghi am -> {}", path.display());
                                    rec_path = Some(path);
                                    rec_start = Some(Instant::now());
                                }
                                Err(e) => status_msg = format!("Loi tao file WAV: {e}"),
                            }
                        }
                    }
                    // [M] Phím Tab: Chuyển sang micro tiếp theo
                    KeyCode::Tab if devices.len() > 1 => {
                        if rec_start.is_some() {
                            if let Some(msg) = stop_recording(&wav_writer, &mut rec_path) {
                                status_msg = msg;
                            }
                            rec_start = None;
                        }
                        let next_idx = (dev_idx + 1) % devices.len();
                        drop(active_stream);
                        match start_mic_stream(
                            &devices[next_idx],
                            Arc::clone(&shared_rms),
                            Arc::clone(&wav_writer),
                        ) {
                            Ok((new_stream, new_cfg, new_spec)) => {
                                active_stream = new_stream;
                                cfg_info = new_cfg;
                                wav_spec = new_spec;
                                dev_idx = next_idx;
                                dev_name = devices[dev_idx]
                                    .name()
                                    .unwrap_or_else(|_| "Unknown Mic".into());
                                status_msg = format!("Da chuyen sang: {dev_name}");
                            }
                            Err(e) => {
                                // Nếu micro mới lỗi, mở lại micro cũ
                                status_msg = format!("Khong mo duoc mic moi ({e})");
                                let (old_stream, old_cfg, old_spec) = start_mic_stream(
                                    &devices[dev_idx],
                                    Arc::clone(&shared_rms),
                                    Arc::clone(&wav_writer),
                                )?;
                                active_stream = old_stream;
                                cfg_info = old_cfg;
                                wav_spec = old_spec;
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    // [M] Đảm bảo đóng file .wav sạch sẽ nếu người dùng bấm q lúc đang ghi âm
    if rec_start.is_some() {
        let _ = stop_recording(&wav_writer, &mut rec_path);
    }
    drop(active_stream);

    disable_raw_mode()?;
    execute!(terminal.backend_mut(), LeaveAlternateScreen)?;
    terminal.show_cursor()?;

    Ok(())
}

// 3. Chạy và kiểm tra
// PowerShell

// cargo run
// Bấm R để bắt đầu ghi âm (thanh tiêu đề chuyển đỏ [REC 01s]), nói vài câu rồi bấm R lần nữa để dừng và lưu vào recordings\rec_....wav.

// Bấm Tab (nếu máy có từ 2 thiết bị thu âm trở lên) để đổi micro ngay lập tức.

// Mở thư mục recordings (explorer .\recordings) và nghe lại file .wav vừa ghi.

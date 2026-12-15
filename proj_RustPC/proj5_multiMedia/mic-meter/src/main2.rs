// Sang Bước 2 của mic-meter: gắn ratatui + crossterm để dựng giao diện TUI trực quan 30 FPS gồm thanh VU-meter đổi màu (Xanh → Vàng → Đỏ), chỉ số giữ đỉnh (Peak Hold) và biểu đồ sóng mức âm thanh (Sparkline) chạy theo thời gian thực.

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::SampleFormat;
use crossterm::{
    event::{self, Event, KeyCode},
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
}; // [M] Điều khiển chế độ TUI & đọc phím bấm không chặn
use ratatui::{
    backend::CrosstermBackend,
    layout::{Constraint, Direction, Layout},
    style::{Color, Modifier, Style},
    widgets::{Block, Borders, Gauge, Paragraph, Sparkline},
    Terminal,
}; // [M] Các widget vẽ VU-meter & biểu đồ sóng âm
use std::collections::VecDeque; // [M] Lưu lịch sử mức âm thanh cho Sparkline
use std::io;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant}; // [M] Thêm Instant để giữ đỉnh Peak Hold

const HISTORY_LEN: usize = 80; // [M] Số cột lịch sử hiển thị trên Sparkline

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

// [M] Đổi màu thanh VU-meter theo ngưỡng dB: Xanh (an toàn) -> Vàng (lớn) -> Đỏ (sắp vỡ tiếng)
fn db_to_color(db: f32) -> Color {
    if db >= -6.0 {
        Color::Red
    } else if db >= -18.0 {
        Color::Yellow
    } else {
        Color::Green
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let host = cpal::default_host();
    let device = host
        .default_input_device()
        .ok_or("Khong tim thay micro mac dinh nao tren may!")?;
    let dev_name = device.name().unwrap_or_else(|_| "Default Mic".into());
    let config = device.default_input_config()?;
    let cfg_info = format!(
        "{} Hz | {} kenh | {:?}",
        config.sample_rate().0,
        config.channels(),
        config.sample_format()
    );

    let shared_rms = Arc::new(Mutex::new(0.0_f32));
    let rms_for_cb = Arc::clone(&shared_rms);
    let err_fn = |err| eprintln!("[LOI AUDIO STREAM] {err}");

    let stream = match config.sample_format() {
        SampleFormat::F32 => device.build_input_stream(
            &config.into(),
            move |data: &[f32], _| {
                if let Ok(mut guard) = rms_for_cb.lock() {
                    *guard = calc_rms(data);
                }
            },
            err_fn,
            None,
        )?,
        SampleFormat::I16 => device.build_input_stream(
            &config.into(),
            move |data: &[i16], _| {
                let norm: Vec<f32> = data.iter().map(|&s| s as f32 / 32768.0).collect();
                if let Ok(mut guard) = rms_for_cb.lock() {
                    *guard = calc_rms(&norm);
                }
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
                if let Ok(mut guard) = rms_for_cb.lock() {
                    *guard = calc_rms(&norm);
                }
            },
            err_fn,
            None,
        )?,
        other => return Err(format!("Khong ho tro dinh dang mau: {other:?}").into()),
    };

    stream.play()?;

    // [M] Khởi tạo chế độ TUI (Raw Mode + Alternate Screen)
    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    // [M] Trạng thái lịch sử sóng âm & giữ đỉnh (Peak Hold)
    let mut history: VecDeque<u64> = VecDeque::from(vec![0; HISTORY_LEN]);
    let mut peak_db: f32 = -60.0;
    let mut peak_time = Instant::now();

    // [M] Vòng lặp vẽ giao diện TUI ~30 FPS (33ms/frame)
    loop {
        let rms = *shared_rms.lock().unwrap();
        let db = rms_to_db(rms);
        let level = ((db + 60.0) / 60.0).clamp(0.0, 1.0);
        let pct = (level * 100.0).round() as u64;

        // Cập nhật Peak Hold: giữ đỉnh cao nhất trong 1.5 giây rồi giảm dần
        if db >= peak_db {
            peak_db = db;
            peak_time = Instant::now();
        } else if peak_time.elapsed() > Duration::from_millis(1500) {
            peak_db = (peak_db - 1.5).max(db);
        }

        // Đẩy mức âm thanh mới vào lịch sử Sparkline
        history.pop_front();
        history.push_back(pct);
        let spark_data: Vec<u64> = history.iter().copied().collect();

        terminal.draw(|f| {
            let chunks = Layout::default()
                .direction(Direction::Vertical)
                .margin(1)
                .constraints([
                    Constraint::Length(3), // Thanh thông tin micro
                    Constraint::Length(3), // Thanh VU-Meter
                    Constraint::Min(6),    // Biểu đồ Sparkline
                    Constraint::Length(1), // Dòng hướng dẫn phím
                ])
                .split(f.area());

            // 1. Thông tin thiết bị
            let header = Paragraph::new(format!("Mic: {dev_name}  |  {cfg_info}")).block(
                Block::default()
                    .borders(Borders::ALL)
                    .title(" mic-meter (RustPC) "),
            );
            f.render_widget(header, chunks[0]);

            // 2. Thanh VU-Meter đổi màu theo dB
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

            // 3. Biểu đồ sóng mức âm thanh (Sparkline)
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

            // 4. Thanh trạng thái phím bấm
            let footer = Paragraph::new(
                " Bam 'q' hoac 'Esc' de thoat | Thu noi hoac vo tay de xem Peak Hold ",
            )
            .style(Style::default().fg(Color::DarkGray));
            f.render_widget(footer, chunks[3]);
        })?;

        // Bắt phím thoát (q / Esc) với timeout 33ms (~30 FPS)
        if event::poll(Duration::from_millis(33))? {
            if let Event::Key(key) = event::read()? {
                if matches!(key.code, KeyCode::Char('q') | KeyCode::Esc) {
                    break;
                }
            }
        }
    }

    // [M] Khôi phục lại terminal bình thường khi thoát
    disable_raw_mode()?;
    execute!(terminal.backend_mut(), LeaveAlternateScreen)?;
    terminal.show_cursor()?;

    Ok(())
}

// 3. Chạy và kiểm tra
// PowerShell

// cargo run
// Thử nói nhỏ (thanh VU-Meter màu Xanh), nói to (chuyển Vàng) và vỗ tay sát micro (nhảy Đỏ), quan sát chỉ số Peak giữ lại 1.5 giây trước khi hạ dần và đồ thị Sparkline chạy mượt phía dưới.

// Bấm q hoặc Esc để thoát sạch.

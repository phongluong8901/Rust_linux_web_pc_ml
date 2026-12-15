// Sang Bước 3 (bước cuối của serial-monitor): thêm cơ chế tự động kết nối lại (Auto-Reconnect) khi rút/cắm cáp USB hoặc nạp lại firmware, và phím Ctrl+S để bật/tắt ghi log trực tiếp ra file .txt kèm timestamp.

use crossterm::{
    event::{self, Event, KeyCode, KeyModifiers}, // [M] Thêm KeyModifiers để bắt Ctrl+S / Ctrl+L gọn hơn
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
};
use ratatui::{
    backend::CrosstermBackend,
    layout::{Constraint, Direction, Layout},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, List, ListItem, Paragraph},
    Terminal,
};
use serialport::SerialPortType;
use std::env;
use std::fs::{self, File}; // [M] Tạo thư mục logs/ và ghi file .txt
use std::io::{self, Read, Write};
use std::path::PathBuf; // [M] Đường dẫn file log đầu ra
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc::{self, Receiver, Sender},
    Arc,
};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH}; // [M] Timestamp cho tên file và từng dòng log

const MAX_LOG_LINES: usize = 500;
const LOG_DIR: &str = "logs"; // [M] Thư mục lưu file log UART

#[derive(PartialEq, Eq)]
enum InputMode {
    Send,
    Filter,
}

// [M] Lấy mốc thời gian Unix (giây) để gắn timestamp khi ghi file log
fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn list_ports() -> Result<(), Box<dyn std::error::Error>> {
    let ports = serialport::available_ports()?;
    if ports.is_empty() {
        println!("Khong tim thay cong COM/Serial nao dang cam tren may.");
        return Ok(());
    }

    println!("Danh sach cong COM tim thay ({}):", ports.len());
    for p in ports {
        let detail = match p.port_type {
            SerialPortType::UsbPort(info) => {
                let prod = info.product.unwrap_or_else(|| "USB Serial".into());
                format!("{prod} (VID:{:04X} PID:{:04X})", info.vid, info.pid)
            }
            SerialPortType::BluetoothPort => "Bluetooth Serial".into(),
            SerialPortType::PciPort => "PCI Serial".into(),
            SerialPortType::Unknown => "Unknown".into(),
        };
        println!("  - {:8} | {detail}", p.port_name);
    }
    Ok(())
}

fn style_log_line(line: &str) -> Line<'_> {
    let upper = line.to_ascii_uppercase();
    let style = if line.starts_with("[TX]") {
        Style::default()
            .fg(Color::Cyan)
            .add_modifier(Modifier::BOLD)
    } else if upper.contains("ERROR") || upper.contains("FAIL") || upper.contains("LOI") {
        Style::default().fg(Color::Red).add_modifier(Modifier::BOLD)
    } else if upper.contains("WARN") {
        Style::default().fg(Color::Yellow)
    } else if upper.contains("OK") || upper.contains("INFO") || upper.contains("READY") {
        Style::default().fg(Color::Green)
    } else {
        Style::default().fg(Color::White)
    };
    Line::from(Span::styled(line, style))
}

fn run_tui(
    title: String,
    rx_logs: Receiver<String>,
    tx_cmd: Sender<String>,
    running: Arc<AtomicBool>,
) -> Result<(), Box<dyn std::error::Error>> {
    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    let mut logs: Vec<String> = vec![format!("[INFO] Da mo phien: {title}")];
    let mut input_buf = String::new();
    let mut filter_text = String::new();
    let mut mode = InputMode::Send;
    let mut log_file: Option<(PathBuf, File)> = None; // [M] File đang ghi log trực tiếp (nếu bật Ctrl+S)

    loop {
        // 1. Hút log mới từ luồng nền và đồng thời ghi ra file nếu đang bật ghi log
        while let Ok(line) = rx_logs.try_recv() {
            if let Some((_, ref mut f)) = log_file {
                let _ = writeln!(f, "[{}] {line}", now_secs());
            }
            logs.push(line);
            if logs.len() > MAX_LOG_LINES {
                logs.remove(0);
            }
        }

        // 2. Vẽ giao diện TUI
        terminal.draw(|f| {
            let chunks = Layout::default()
                .direction(Direction::Vertical)
                .margin(1)
                .constraints([
                    Constraint::Min(6),
                    Constraint::Length(3),
                    Constraint::Length(1),
                ])
                .split(f.area());

            let keyword = filter_text.to_ascii_lowercase();
            let filtered: Vec<ListItem> = logs
                .iter()
                .filter(|l| keyword.is_empty() || l.to_ascii_lowercase().contains(&keyword))
                .map(|l| ListItem::new(style_log_line(l)))
                .collect();

            let visible_rows = chunks[0].height.saturating_sub(2) as usize;
            let skip = filtered.len().saturating_sub(visible_rows);
            let visible_items: Vec<ListItem> = filtered.into_iter().skip(skip).collect();

            let filter_badge = if filter_text.is_empty() {
                String::new()
            } else {
                format!(" | Filter: '{filter_text}'")
            };
            // [M] Hiển thị nhãn [LOG: ON] trên thanh tiêu đề khi đang ghi file
            let rec_badge = if log_file.is_some() {
                " | [LOG: ON]"
            } else {
                ""
            };

            let log_list =
                List::new(visible_items).block(Block::default().borders(Borders::ALL).title(
                    format!(" {title}{filter_badge}{rec_badge} ({} dong) ", logs.len()),
                ));
            f.render_widget(log_list, chunks[0]);

            let (box_title, box_content, box_color) = match mode {
                InputMode::Send => (
                    " Gui lenh UART (Enter de gui) ",
                    input_buf.as_str(),
                    Color::Cyan,
                ),
                InputMode::Filter => (
                    " Loc log (go tu khoa, Enter/Esc de xong) ",
                    filter_text.as_str(),
                    Color::Yellow,
                ),
            };
            let input_widget = Paragraph::new(box_content)
                .style(Style::default().fg(Color::White))
                .block(
                    Block::default()
                        .borders(Borders::ALL)
                        .border_style(Style::default().fg(box_color))
                        .title(box_title),
                );
            f.render_widget(input_widget, chunks[1]);

            let footer = Paragraph::new(
                " [Enter] Gui | [/] Loc | [Ctrl+S] Ghi/Dung file log | [Ctrl+L] Xoa | [Esc] Thoat ",
            )
            .style(Style::default().fg(Color::DarkGray));
            f.render_widget(footer, chunks[2]);
        })?;

        // 3. Bắt sự kiện bàn phím
        if event::poll(Duration::from_millis(33))? {
            if let Event::Key(key) = event::read()? {
                match (&mode, key.code) {
                    (InputMode::Filter, KeyCode::Esc | KeyCode::Enter) => mode = InputMode::Send,
                    (InputMode::Filter, KeyCode::Backspace) => {
                        filter_text.pop();
                    }
                    (InputMode::Filter, KeyCode::Char(c)) => filter_text.push(c),

                    (InputMode::Send, KeyCode::Esc) => break,
                    (InputMode::Send, KeyCode::Char('l'))
                        if key.modifiers.contains(KeyModifiers::CONTROL) =>
                    {
                        logs.clear();
                    }
                    // [M] Ctrl+S: Bật / Tắt ghi log trực tiếp ra file logs/serial_<ts>.txt
                    (InputMode::Send, KeyCode::Char('s'))
                        if key.modifiers.contains(KeyModifiers::CONTROL) =>
                    {
                        if let Some((path, _)) = log_file.take() {
                            logs.push(format!("[INFO] Da dung ghi file log: {}", path.display()));
                        } else {
                            let _ = fs::create_dir_all(LOG_DIR);
                            let path =
                                PathBuf::from(LOG_DIR).join(format!("serial_{}.txt", now_secs()));
                            match File::create(&path) {
                                Ok(mut f) => {
                                    // Lưu trước toàn bộ log hiện có trên màn hình vào file
                                    for line in &logs {
                                        let _ = writeln!(f, "{line}");
                                    }
                                    logs.push(format!("[OK] Bat ghi log -> {}", path.display()));
                                    log_file = Some((path, f));
                                }
                                Err(e) => {
                                    logs.push(format!("[ERROR] Khong tao duoc file log: {e}"))
                                }
                            }
                        }
                    }
                    (InputMode::Send, KeyCode::Char('/')) if input_buf.is_empty() => {
                        mode = InputMode::Filter;
                    }
                    (InputMode::Send, KeyCode::Backspace) => {
                        input_buf.pop();
                    }
                    (InputMode::Send, KeyCode::Enter) => {
                        let cmd = input_buf.trim().to_string();
                        input_buf.clear();
                        if !cmd.is_empty() {
                            let tx_line = format!("[TX] {cmd}");
                            if let Some((_, ref mut f)) = log_file {
                                let _ = writeln!(f, "[{}] {tx_line}", now_secs());
                            }
                            logs.push(tx_line);
                            let _ = tx_cmd.send(cmd);
                        }
                    }
                    (InputMode::Send, KeyCode::Char(c)) => input_buf.push(c),
                    _ => {}
                }
            }
        }
    }

    running.store(false, Ordering::Relaxed);
    disable_raw_mode()?;
    execute!(terminal.backend_mut(), LeaveAlternateScreen)?;
    terminal.show_cursor()?;
    Ok(())
}

// [M] Mở cổng COM với vòng lặp Auto-Reconnect: tự động chờ và kết nối lại khi rút/cắm USB
fn open_serial_tui(port_name: &str, baud_rate: u32) -> Result<(), Box<dyn std::error::Error>> {
    let running = Arc::new(AtomicBool::new(true));
    let (tx_logs, rx_logs) = mpsc::channel::<String>();
    let (tx_cmd, rx_cmd) = mpsc::channel::<String>();

    let run_bg = Arc::clone(&running);
    let port_str = port_name.to_string();

    thread::spawn(move || {
        let mut buf = [0_u8; 512];
        let mut line_acc = String::new();

        while run_bg.load(Ordering::Relaxed) {
            // 1. Thử mở cổng COM; nếu chưa cắm USB -> báo WARN và chờ 2 giây thử lại
            let mut port = match serialport::new(&port_str, baud_rate)
                .timeout(Duration::from_millis(50))
                .open()
            {
                Ok(p) => {
                    let _ = tx_logs.send(format!("[OK] Da ket noi {port_str} @ {baud_rate} baud!"));
                    p
                }
                Err(e) => {
                    let _ = tx_logs.send(format!(
                        "[WARN] Dang cho {port_str} ({e}) — thu lai sau 2s..."
                    ));
                    for _ in 0..20 {
                        if !run_bg.load(Ordering::Relaxed) {
                            return;
                        }
                        thread::sleep(Duration::from_millis(100));
                    }
                    continue;
                }
            };

            // 2. Vòng lặp đọc/ghi 2 chiều khi cổng đang kết nối
            while run_bg.load(Ordering::Relaxed) {
                // Gửi hết các lệnh người dùng vừa gõ trong TUI
                while let Ok(cmd) = rx_cmd.try_recv() {
                    let payload = format!("{cmd}\r\n");
                    if let Err(e) = port
                        .write_all(payload.as_bytes())
                        .and_then(|_| port.flush())
                    {
                        let _ = tx_logs.send(format!("[ERROR] Loi ghi UART: {e}"));
                        break;
                    }
                }

                // Đọc dữ liệu từ mạch gửi lên
                match port.read(&mut buf) {
                    Ok(n) if n > 0 => {
                        let chunk = String::from_utf8_lossy(&buf[..n]);
                        for ch in chunk.chars() {
                            if ch == '\n' {
                                let clean = line_acc.trim_end_matches('\r').to_string();
                                if !clean.is_empty() {
                                    let _ = tx_logs.send(clean);
                                }
                                line_acc.clear();
                            } else {
                                line_acc.push(ch);
                            }
                        }
                    }
                    Ok(_) => {}
                    Err(ref e) if e.kind() == io::ErrorKind::TimedOut => continue,
                    Err(e) => {
                        let _ = tx_logs.send(format!(
                            "[ERROR] Mat ket noi {port_str} ({e}) — tu dong ket noi lai..."
                        ));
                        break; // Thoát vòng lặp trong -> quay ra vòng lặp ngoài để Auto-Reconnect
                    }
                }
            }
        }
    });

    run_tui(
        format!("{port_name} @ {baud_rate}"),
        rx_logs,
        tx_cmd,
        running,
    )
}

fn run_demo_tui() -> Result<(), Box<dyn std::error::Error>> {
    let running = Arc::new(AtomicBool::new(true));
    let (tx_logs, rx_logs) = mpsc::channel::<String>();
    let (tx_cmd, rx_cmd) = mpsc::channel::<String>();

    let run_sim = Arc::clone(&running);
    let tx_sim = tx_logs.clone();
    thread::spawn(move || {
        let samples = [
            "[INFO] ESP32-S3 boot complete (CPU 240MHz)",
            "[OK] WiFi connected -> 192.168.1.42",
            "[INFO] Sensor temp=31.4C hum=62%",
            "[WARN] Battery voltage low: 3.45V",
            "[ERROR] I2C NACK on address 0x3C (retry...)",
            "[OK] I2C recovered successfully",
        ];
        let mut idx = 0_usize;
        while run_sim.load(Ordering::Relaxed) {
            let _ = tx_sim.send(samples[idx % samples.len()].to_string());
            idx += 1;
            thread::sleep(Duration::from_millis(1200));
        }
    });

    thread::spawn(move || {
        while let Ok(cmd) = rx_cmd.recv() {
            let _ = tx_logs.send(format!("[OK] Demo device received: '{cmd}'"));
        }
    });

    run_tui("DEMO-UART @ 115200".into(), rx_logs, tx_cmd, running)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = env::args().collect();

    match args.get(1).map(String::as_str) {
        None | Some("list") => list_ports()?,
        Some("demo") => run_demo_tui()?,
        Some("open") => {
            let Some(port) = args.get(2) else {
                eprintln!("Thieu ten cong COM! Vi du: cargo run -- open COM3 115200");
                return Ok(());
            };
            let baud = args
                .get(3)
                .and_then(|s| s.parse::<u32>().ok())
                .unwrap_or(115200);
            open_serial_tui(port, baud)?;
        }
        Some(other) => {
            eprintln!("Lenh khong hop le: '{other}'.");
            eprintln!("Cach dung:");
            eprintln!("  cargo run -- list");
            eprintln!("  cargo run -- demo");
            eprintln!("  cargo run -- open <COMx> [baud_rate]");
        }
    }

    Ok(())
}

// 2. Chạy và kiểm tra
// PowerShell

// # 1. Test ghi file log với Ctrl+S trên chế độ demo
// cargo run -- demo
// # -> Bấm Ctrl+S để bật [LOG: ON], chờ vài dòng log chạy rồi bấm Ctrl+S để dừng, kiểm tra thư mục logs\

// # 2. Test Auto-Reconnect khi chưa cắm mạch
// cargo run -- open COM3 115200
// # -> TUI mở ngay và báo "[WARN] Dang cho COM3 ... — thu lai sau 2s..." (cắm USB vào là

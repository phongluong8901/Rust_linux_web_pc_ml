// (Lưu ý nhỏ: lệnh list chỉ thấy COM1 do máy chưa cắm mạch USB-UART nào vào COM3, nên open COM3 báo NoDevice là đúng. Ở Bước 2 này mình thêm luôn chế độ demo giả lập luồng log UART để bạn test giao diện TUI, lọc màu và gửi lệnh ngay mà chưa cần cắm mạch thật).

// Sang Bước 2 của serial-monitor: gắn ratatui + crossterm dựng giao diện TUI chuyên nghiệp gồm tự động tô màu log (ERROR đỏ, WARN vàng, OK/INFO xanh, lệnh gửi [TX] xanh dương), khung gõ lệnh gửi trực tiếp và lọc log theo từ khóa.

use crossterm::{
    event::{self, Event, KeyCode},
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
}; // [M] Điều khiển TUI & đọc phím bấm không chặn
use ratatui::{
    backend::CrosstermBackend,
    layout::{Constraint, Direction, Layout},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, List, ListItem, Paragraph},
    Terminal,
}; // [M] Các widget vẽ danh sách log tô màu & ô nhập liệu
use serialport::SerialPortType;
use std::env;
use std::io::{self, Read, Write};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc::{self, Receiver, Sender}, // [M] Kênh truyền log từ luồng đọc UART sang luồng vẽ TUI
    Arc,
};
use std::thread;
use std::time::Duration;

const MAX_LOG_LINES: usize = 500; // [M] Giữ tối đa 500 dòng log gần nhất trên RAM

// [M] Chế độ gõ phím hiện tại của TUI
#[derive(PartialEq, Eq)]
enum InputMode {
    Send,   // Đang gõ lệnh để gửi xuống cổng COM (bấm Enter để gửi)
    Filter, // Đang gõ từ khóa lọc log (bấm / để bật, Esc để thoát)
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

// [M] Tự động chọn màu hiển thị dựa theo nội dung từng dòng log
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

// [M] Vòng lặp giao diện TUI dùng chung cho cả cổng COM thật và chế độ `demo`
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

    loop {
        // 1. Hút toàn bộ dòng log mới từ luồng nền (không chặn TUI)
        while let Ok(line) = rx_logs.try_recv() {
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
                    Constraint::Min(6),    // Khung hiển thị log UART
                    Constraint::Length(3), // Khung nhập lệnh hoặc từ khóa lọc
                    Constraint::Length(1), // Thanh hướng dẫn phím tắt
                ])
                .split(f.area());

            // Lọc log theo từ khóa (không phân biệt hoa/thường)
            let keyword = filter_text.to_ascii_lowercase();
            let filtered: Vec<ListItem> = logs
                .iter()
                .filter(|l| keyword.is_empty() || l.to_ascii_lowercase().contains(&keyword))
                .map(|l| ListItem::new(style_log_line(l)))
                .collect();

            // Tự động cắt lấy đúng số dòng vừa khít chiều cao khung để luôn cuộn xuống cuối
            let visible_rows = chunks[0].height.saturating_sub(2) as usize;
            let skip = filtered.len().saturating_sub(visible_rows);
            let visible_items: Vec<ListItem> = filtered.into_iter().skip(skip).collect();

            let filter_badge = if filter_text.is_empty() {
                String::new()
            } else {
                format!(" | Filter: '{filter_text}'")
            };
            let log_list = List::new(visible_items).block(
                Block::default()
                    .borders(Borders::ALL)
                    .title(format!(" {title}{filter_badge} ({} dong) ", logs.len())),
            );
            f.render_widget(log_list, chunks[0]);

            // Ô nhập liệu thay đổi tiêu đề & màu viền tùy theo chế độ Send / Filter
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
                " [Enter] Gui lenh | [/] Loc log | [Ctrl+L] Xoa man hinh | [Esc] Thoat ",
            )
            .style(Style::default().fg(Color::DarkGray));
            f.render_widget(footer, chunks[2]);
        })?;

        // 3. Bắt sự kiện bàn phím (~30 FPS)
        if event::poll(Duration::from_millis(33))? {
            if let Event::Key(key) = event::read()? {
                match (&mode, key.code) {
                    // Đang ở chế độ lọc log
                    (InputMode::Filter, KeyCode::Esc | KeyCode::Enter) => mode = InputMode::Send,
                    (InputMode::Filter, KeyCode::Backspace) => {
                        filter_text.pop();
                    }
                    (InputMode::Filter, KeyCode::Char(c)) => filter_text.push(c),

                    // Đang ở chế độ gửi lệnh
                    (InputMode::Send, KeyCode::Esc) => break,
                    (InputMode::Send, KeyCode::Char('l'))
                        if key.modifiers.contains(event::KeyModifiers::CONTROL) =>
                    {
                        logs.clear();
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
                            logs.push(format!("[TX] {cmd}"));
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

// [M] Mở cổng COM thật và nối vào giao diện TUI
fn open_serial_tui(port_name: &str, baud_rate: u32) -> Result<(), Box<dyn std::error::Error>> {
    let mut writer = serialport::new(port_name, baud_rate)
        .timeout(Duration::from_millis(100))
        .open()?;
    let mut reader = writer.try_clone()?;

    let running = Arc::new(AtomicBool::new(true));
    let (tx_logs, rx_logs) = mpsc::channel::<String>();
    let (tx_cmd, rx_cmd) = mpsc::channel::<String>();

    // Luồng nền 1: Đọc byte từ UART, ghép theo từng dòng '\n' rồi đẩy sang TUI
    let run_r = Arc::clone(&running);
    let tx_r = tx_logs.clone();
    thread::spawn(move || {
        let mut buf = [0_u8; 512];
        let mut line_acc = String::new();
        while run_r.load(Ordering::Relaxed) {
            match reader.read(&mut buf) {
                Ok(n) if n > 0 => {
                    let chunk = String::from_utf8_lossy(&buf[..n]);
                    for ch in chunk.chars() {
                        if ch == '\n' {
                            let clean = line_acc.trim_end_matches('\r').to_string();
                            if !clean.is_empty() {
                                let _ = tx_r.send(clean);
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
                    let _ = tx_r.send(format!("[ERROR] Mat ket noi cong COM: {e}"));
                    break;
                }
            }
        }
    });

    // Luồng nền 2: Nhận lệnh từ ô nhập TUI và ghi xuống cổng COM
    let tx_w = tx_logs;
    thread::spawn(move || {
        while let Ok(cmd) = rx_cmd.recv() {
            let payload = format!("{cmd}\r\n");
            if let Err(e) = writer
                .write_all(payload.as_bytes())
                .and_then(|_| writer.flush())
            {
                let _ = tx_w.send(format!("[ERROR] Loi ghi UART: {e}"));
                break;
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

// [M] Chế độ giả lập thiết bị UART để test TUI, tô màu & lọc log ngay khi chưa cắm mạch thật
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

    // Phản hồi lại lệnh người dùng gõ trong chế độ demo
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
        Some("demo") => run_demo_tui()?, // [M] Chạy thử TUI không cần cắm mạch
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

// 3. Chạy và kiểm tra
// PowerShell

// # Test ngay giao diện TUI tô màu, lọc log & gửi lệnh mà chưa cần cắm mạch:
// cargo run -- demo
// Quan sát các dòng [INFO]/[OK] màu xanh lá, [WARN] màu vàng, [ERROR] màu đỏ.

// Gõ lệnh bất kỳ (vd: AT+STATUS) rồi bấm Enter → hiện [TX] AT+STATUS màu xanh dương và thiết bị phản hồi lại ngay.

// Khi ô nhập đang trống, bấm phím /, gõ error để lọc riêng các dòng lỗi; bấm Enter để quay lại gõ lệnh, hoặc bấm Esc để thoát.

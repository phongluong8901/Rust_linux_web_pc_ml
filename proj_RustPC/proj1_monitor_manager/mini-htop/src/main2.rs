// Sang Bước 2: Bảng danh sách tiến trình (Process Table) + Sắp xếp CPU/RAM + Phím k để Kill tiến trình.

// Phần mới đổ thẳng vào vùng trống chunks[4] đã chừa sẵn ở Bước 1:

// Di chuyển dòng: Phím mũi tên Up / Down để chọn tiến trình trong bảng (lọc KeyEventKind::Press để trên Windows không bị nhảy 2 dòng mỗi lần bấm).

// Đổi tiêu chí sắp xếp: Phím c sắp xếp giảm dần theo CPU, phím m sắp xếp giảm dần theo RAM.

// Kill tiến trình: Phím k gửi lệnh dừng tới tiến trình đang chọn và báo kết quả ngay trên thanh tiêu đề.

use crossterm::event::{self, Event, KeyCode, KeyEventKind}; // [M] Thêm KeyEventKind để lọc sự kiện nhấn phím trên Windows
use ratatui::{
    layout::{Constraint, Direction, Layout},
    style::{Color, Style, Stylize},
    widgets::{Block, Borders, Cell, Gauge, Paragraph, Row, Table, TableState}, // [M] Các widget vẽ bảng có con trỏ chọn dòng
    Frame,
};
use std::io;
use std::time::{Duration, Instant};
use sysinfo::{Pid, ProcessesToUpdate, System}; // [M] Pid định danh tiến trình; ProcessesToUpdate cấu hình quét process

// Tiêu chí sắp xếp bảng tiến trình
#[derive(Clone, Copy, PartialEq, Eq)]
enum SortBy {
    Cpu,
    Memory,
}

// Bản chụp gọn của 1 tiến trình để dễ sắp xếp và vẽ lên bảng
struct ProcEntry {
    pid: Pid,
    name: String,
    cpu: f32,
    memory: u64,
}

fn bytes_to_gb(bytes: u64) -> f64 {
    bytes as f64 / 1_073_741_824.0
}

fn bytes_to_mb(bytes: u64) -> f64 {
    bytes as f64 / 1_048_576.0
}

// Gom danh sách tiến trình từ sysinfo, sắp xếp giảm dần và giữ top 100 cho nhẹ khung hình
fn collect_processes(sys: &System, sort_by: SortBy) -> Vec<ProcEntry> {
    let mut list: Vec<ProcEntry> = sys
        .processes()
        .iter()
        .map(|(&pid, proc_)| ProcEntry {
            pid,
            name: proc_.name().to_string_lossy().into_owned(), // sysinfo 0.33 trả &OsStr nên chuyển sang String an toàn
            cpu: proc_.cpu_usage(),
            memory: proc_.memory(),
        })
        .collect();

    match sort_by {
        SortBy::Cpu => list.sort_by(|a, b| b.cpu.total_cmp(&a.cpu)), // total_cmp so sánh f32 an toàn kể cả khi gặp NaN
        SortBy::Memory => list.sort_by(|a, b| b.memory.cmp(&a.memory)),
    }

    list.truncate(100);
    list
}

// Giữ vị trí dòng đang chọn luôn hợp lệ sau khi danh sách tiến trình thay đổi độ dài
fn clamp_selection(state: &mut TableState, len: usize) {
    if len == 0 {
        state.select(None);
        return;
    }
    let idx = state.selected().unwrap_or(0).min(len - 1);
    state.select(Some(idx));
}

fn draw_ui(
    frame: &mut Frame,
    sys: &System,
    procs: &[ProcEntry],
    table_state: &mut TableState,
    sort_by: SortBy,
    status_msg: &str,
) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .margin(1)
        .constraints([
            Constraint::Length(3), // chunks[0]: Tiêu đề + phím tắt + trạng thái kill
            Constraint::Length(3), // chunks[1]: Thanh CPU
            Constraint::Length(3), // chunks[2]: Thanh RAM
            Constraint::Length(3), // chunks[3]: Thanh Swap
            Constraint::Min(6),    // chunks[4]: Bảng danh sách tiến trình
        ])
        .split(frame.area());

    // 1. Tiêu đề kèm hướng dẫn phím tắt và thông báo thao tác gần nhất
    let header_text = if status_msg.is_empty() {
        " Up/Down: chon | c: sort CPU | m: sort RAM | k: kill | q: thoat ".to_string()
    } else {
        format!(" {status_msg}  (Up/Down | c/m | k | q) ")
    };
    let header = Paragraph::new(header_text)
        .bold()
        .style(Style::default().fg(Color::Cyan))
        .block(
            Block::default()
                .borders(Borders::ALL)
                .title(" mini-htop (RustPC) "),
        );
    frame.render_widget(header, chunks[0]);

    // 2. Thanh CPU tổng
    let cpu_usage = sys.global_cpu_usage();
    let cpu_gauge = Gauge::default()
        .block(Block::default().borders(Borders::ALL).title(" CPU Usage "))
        .gauge_style(Style::default().fg(Color::Green))
        .percent(cpu_usage.clamp(0.0, 100.0) as u16)
        .label(format!("{cpu_usage:.1}%"));
    frame.render_widget(cpu_gauge, chunks[1]);

    // 3. Thanh RAM
    let used_mem = sys.used_memory();
    let total_mem = sys.total_memory().max(1);
    let mem_ratio = used_mem as f64 / total_mem as f64;
    let ram_gauge = Gauge::default()
        .block(
            Block::default()
                .borders(Borders::ALL)
                .title(" Memory (RAM) "),
        )
        .gauge_style(Style::default().fg(Color::Yellow))
        .ratio(mem_ratio.clamp(0.0, 1.0))
        .label(format!(
            "{:.2} GB / {:.2} GB ({:.1}%)",
            bytes_to_gb(used_mem),
            bytes_to_gb(total_mem),
            mem_ratio * 100.0
        ));
    frame.render_widget(ram_gauge, chunks[2]);

    // 4. Thanh Swap
    let used_swap = sys.used_swap();
    let total_swap = sys.total_swap().max(1);
    let swap_ratio = used_swap as f64 / total_swap as f64;
    let swap_gauge = Gauge::default()
        .block(Block::default().borders(Borders::ALL).title(" Swap "))
        .gauge_style(Style::default().fg(Color::Magenta))
        .ratio(swap_ratio.clamp(0.0, 1.0))
        .label(format!(
            "{:.2} GB / {:.2} GB ({:.1}%)",
            bytes_to_gb(used_swap),
            bytes_to_gb(total_swap),
            swap_ratio * 100.0
        ));
    frame.render_widget(swap_gauge, chunks[3]);

    // 5. Bảng danh sách tiến trình (hiển thị top 100, tự cuộn theo dòng đang chọn)
    let sort_label = match sort_by {
        SortBy::Cpu => "CPU desc",
        SortBy::Memory => "RAM desc",
    };
    let table_title = format!(" Processes (Top {} | Sort: {sort_label}) ", procs.len());

    let header_row = Row::new(["PID", "Name", "CPU %", "RAM (MB)"])
        .style(Style::default().fg(Color::Yellow).bold())
        .bottom_margin(1);

    let rows = procs.iter().map(|p| {
        Row::new([
            Cell::from(p.pid.as_u32().to_string()),
            Cell::from(p.name.as_str()),
            Cell::from(format!("{:.1}%", p.cpu)),
            Cell::from(format!("{:.1}", bytes_to_mb(p.memory))),
        ])
    });

    let widths = [
        Constraint::Length(9),  // Cột PID
        Constraint::Min(24),    // Cột tên tiến trình (co giãn theo chiều ngang cửa sổ)
        Constraint::Length(10), // Cột CPU %
        Constraint::Length(12), // Cột RAM (MB)
    ];

    let table = Table::new(rows, widths)
        .header(header_row)
        .block(Block::default().borders(Borders::ALL).title(table_title))
        .row_highlight_style(Style::default().bg(Color::DarkGray).fg(Color::White).bold())
        .highlight_symbol(">> ");

    // render_stateful_widget tự động cuộn bảng để dòng trong table_state nằm trong khung nhìn
    frame.render_stateful_widget(table, chunks[4], table_state);
}

fn main() -> io::Result<()> {
    let mut terminal = ratatui::init();
    let mut sys = System::new_all();

    let mut sort_by = SortBy::Cpu;
    let mut procs = collect_processes(&sys, sort_by);
    let mut table_state = TableState::default();
    clamp_selection(&mut table_state, procs.len());
    let mut status_msg = String::new();

    let tick_rate = Duration::from_millis(500);
    let mut last_tick = Instant::now();

    loop {
        terminal.draw(|frame| {
            draw_ui(frame, &sys, &procs, &mut table_state, sort_by, &status_msg);
        })?;

        let timeout = tick_rate.saturating_sub(last_tick.elapsed());
        if event::poll(timeout)? {
            if let Event::Key(key) = event::read()? {
                // Chỉ xử lý khi phím vừa nhấn xuống (tránh nhận đúp sự kiện nhả phím trên Windows)
                if key.kind == KeyEventKind::Press {
                    match key.code {
                        KeyCode::Char('q') => break,
                        KeyCode::Down => {
                            if !procs.is_empty() {
                                let next = table_state
                                    .selected()
                                    .map_or(0, |i| (i + 1).min(procs.len() - 1));
                                table_state.select(Some(next));
                            }
                        }
                        KeyCode::Up => {
                            if !procs.is_empty() {
                                let prev =
                                    table_state.selected().map_or(0, |i| i.saturating_sub(1));
                                table_state.select(Some(prev));
                            }
                        }
                        KeyCode::Char('c') => {
                            sort_by = SortBy::Cpu;
                            procs = collect_processes(&sys, sort_by);
                            clamp_selection(&mut table_state, procs.len());
                            status_msg = "Sap xep theo CPU".to_string();
                        }
                        KeyCode::Char('m') => {
                            sort_by = SortBy::Memory;
                            procs = collect_processes(&sys, sort_by);
                            clamp_selection(&mut table_state, procs.len());
                            status_msg = "Sap xep theo RAM".to_string();
                        }
                        KeyCode::Char('k') => {
                            if let Some(selected) =
                                table_state.selected().and_then(|i| procs.get(i))
                            {
                                let pid = selected.pid;
                                let name = selected.name.clone();
                                let killed = sys.process(pid).is_some_and(|p| p.kill());
                                status_msg = if killed {
                                    format!("Da gui kill toi {name} (PID {pid})")
                                } else {
                                    format!("Khong kill duoc {name} (PID {pid})")
                                };
                                // Cập nhật lại danh sách ngay sau khi kill
                                sys.refresh_processes(ProcessesToUpdate::All, true);
                                procs = collect_processes(&sys, sort_by);
                                clamp_selection(&mut table_state, procs.len());
                            }
                        }
                        _ => {}
                    }
                }
            }
        }

        if last_tick.elapsed() >= tick_rate {
            sys.refresh_cpu_usage();
            sys.refresh_memory();
            sys.refresh_processes(ProcessesToUpdate::All, true); // tham số `true` tự dọn các tiến trình đã tắt
            procs = collect_processes(&sys, sort_by);
            clamp_selection(&mut table_state, procs.len());
            last_tick = Instant::now();
        }
    }

    ratatui::restore();
    Ok(())
}

// . Chạy và kiểm tra
// Mở thử một cửa sổ Notepad để làm mục tiêu test an toàn, sau đó chạy mini-htop:

// PowerShell

// Start-Process notepad
// cargo run
// Bấm m hoặc c để đổi thứ tự sắp xếp giữa RAM và CPU (lưu ý trên CPU đa nhân, sysinfo cộng dồn % theo từng luồng nên tiến trình nặng có thể vượt 100% giống htop).

// Dùng phím Down / Up chọn tới dòng notepad.exe, bấm k — cửa sổ Notepad sẽ đóng lại và thanh tiêu đề hiện Da gui kill toi notepad.exe (PID ...).

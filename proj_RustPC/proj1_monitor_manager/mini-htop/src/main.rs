// Hoàn thiện Bước 3 (bước cuối của mini-htop): Biểu đồ CPU từng nhân, Tìm kiếm tiến trình (/) và Lưu lượng Mạng.

// Ba nâng cấp được gộp gọn vào bố cục hiện tại (xếp CPU tổng cạnh RAM và Swap cạnh Mạng để chừa chỗ cho biểu đồ từng nhân mà không chật màn hình):

// Biểu đồ CPU từng nhân (BarChart): Đọc sys.cpus() và vẽ cột % cho từng luồng/nhân CPU theo thời gian thực.

// Lưu lượng Mạng (sysinfo::Networks): Đo tốc độ tải xuống (RX) và tải lên (TX) mỗi nhịp làm mới (B/s, KB/s hoặc MB/s), kèm tổng dung lượng đã truyền/nhận.

// Tìm kiếm tiến trình (/): Nhấn / để nhập từ khóa lọc theo tên tiến trình hoặc PID (trong lúc gõ, các phím q, c, m, k được nhập như ký tự thường thay vì kích hoạt lệnh); nhấn Enter để giữ bộ lọc hoặc Esc để xóa bộ lọc.

use crossterm::event::{self, Event, KeyCode, KeyEventKind};
use ratatui::{
    layout::{Constraint, Direction, Layout},
    style::{Color, Style, Stylize},
    text::Line, // [M] Nhãn cho từng cột trong biểu đồ CPU từng nhân
    widgets::{
        Bar,
        BarChart,
        BarGroup, // [M] Các widget vẽ biểu đồ cột CPU từng nhân
        Block,
        Borders,
        Cell,
        Gauge,
        Paragraph,
        Row,
        Table,
        TableState,
    },
    Frame,
};
use std::io;
use std::time::{Duration, Instant};
use sysinfo::{Networks, Pid, ProcessesToUpdate, System}; // [M] Thêm Networks để đo lưu lượng mạng

#[derive(Clone, Copy, PartialEq, Eq)]
enum SortBy {
    Cpu,
    Memory,
}

struct ProcEntry {
    pid: Pid,
    name: String,
    cpu: f32,
    memory: u64,
}

// [M] Ảnh chụp tốc độ và tổng lưu lượng mạng tại nhịp gần nhất
#[derive(Default)]
struct NetStats {
    rx_rate: f64,
    tx_rate: f64,
    total_rx: u64,
    total_tx: u64,
}

fn bytes_to_gb(bytes: u64) -> f64 {
    bytes as f64 / 1_073_741_824.0
}

fn bytes_to_mb(bytes: u64) -> f64 {
    bytes as f64 / 1_048_576.0
}

// [M] Định dạng tốc độ mạng gọn theo đơn vị B/s, KB/s hoặc MB/s
fn format_rate(bytes_per_sec: f64) -> String {
    if bytes_per_sec < 1024.0 {
        format!("{bytes_per_sec:.0} B/s")
    } else if bytes_per_sec < 1_048_576.0 {
        format!("{:.1} KB/s", bytes_per_sec / 1024.0)
    } else {
        format!("{:.2} MB/s", bytes_per_sec / 1_048_576.0)
    }
}

// [M] Lọc tiến trình theo tên hoặc PID trước khi sắp xếp và cắt top 100
fn collect_processes(sys: &System, sort_by: SortBy, query: &str) -> Vec<ProcEntry> {
    let needle = query.trim().to_lowercase();

    let mut list: Vec<ProcEntry> = sys
        .processes()
        .iter()
        .filter_map(|(&pid, proc_)| {
            let name = proc_.name().to_string_lossy().into_owned();
            if !needle.is_empty() {
                let name_match = name.to_lowercase().contains(&needle);
                let pid_match = pid.as_u32().to_string().contains(&needle);
                if !name_match && !pid_match {
                    return None;
                }
            }
            Some(ProcEntry {
                pid,
                name,
                cpu: proc_.cpu_usage(),
                memory: proc_.memory(),
            })
        })
        .collect();

    match sort_by {
        SortBy::Cpu => list.sort_by(|a, b| b.cpu.total_cmp(&a.cpu)),
        SortBy::Memory => list.sort_by(|a, b| b.memory.cmp(&a.memory)),
    }

    list.truncate(100);
    list
}

fn clamp_selection(state: &mut TableState, len: usize) {
    if len == 0 {
        state.select(None);
        return;
    }
    let idx = state.selected().unwrap_or(0).min(len - 1);
    state.select(Some(idx));
}

#[allow(clippy::too_many_arguments)]
fn draw_ui(
    frame: &mut Frame,
    sys: &System,
    net: &NetStats,
    procs: &[ProcEntry],
    table_state: &mut TableState,
    sort_by: SortBy,
    search_mode: bool,
    search_query: &str,
    status_msg: &str,
) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .margin(1)
        .constraints([
            Constraint::Length(3), // chunks[0]: Tiêu đề hoặc ô nhập tìm kiếm
            Constraint::Length(3), // chunks[1]: CPU tổng | RAM
            Constraint::Length(3), // chunks[2]: Swap | Lưu lượng Mạng
            Constraint::Length(6), // chunks[3]: Biểu đồ CPU từng nhân
            Constraint::Min(6),    // chunks[4]: Bảng tiến trình
        ])
        .split(frame.area());

    // 1. Thanh tiêu đề / ô tìm kiếm khi nhấn '/'
    let (header_text, header_title, header_color) = if search_mode {
        (
            format!(" /{search_query}_   (Enter: giu loc | Esc: xoa loc) "),
            " Search Process (Name / PID) ",
            Color::Yellow,
        )
    } else if !status_msg.is_empty() {
        (
            format!(" {status_msg}  (Up/Down | /: tim | c/m | k | q) "),
            " mini-htop (RustPC) ",
            Color::Cyan,
        )
    } else {
        (
            " Up/Down: chon | /: tim | Esc: xoa loc | c: CPU | m: RAM | k: kill | q: thoat "
                .to_string(),
            " mini-htop (RustPC) ",
            Color::Cyan,
        )
    };
    let header = Paragraph::new(header_text)
        .bold()
        .style(Style::default().fg(header_color))
        .block(Block::default().borders(Borders::ALL).title(header_title));
    frame.render_widget(header, chunks[0]);

    // 2. Hàng CPU tổng và RAM chia đôi theo chiều ngang
    let top_row = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
        .split(chunks[1]);

    let cpu_usage = sys.global_cpu_usage();
    let cpu_gauge = Gauge::default()
        .block(Block::default().borders(Borders::ALL).title(" CPU Total "))
        .gauge_style(Style::default().fg(Color::Green))
        .percent(cpu_usage.clamp(0.0, 100.0) as u16)
        .label(format!("{cpu_usage:.1}%"));
    frame.render_widget(cpu_gauge, top_row[0]);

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
            "{:.2} / {:.2} GB ({:.1}%)",
            bytes_to_gb(used_mem),
            bytes_to_gb(total_mem),
            mem_ratio * 100.0
        ));
    frame.render_widget(ram_gauge, top_row[1]);

    // 3. Hàng Swap và Lưu lượng Mạng chia đôi theo chiều ngang
    let mid_row = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
        .split(chunks[2]);

    let used_swap = sys.used_swap();
    let total_swap = sys.total_swap().max(1);
    let swap_ratio = used_swap as f64 / total_swap as f64;
    let swap_gauge = Gauge::default()
        .block(Block::default().borders(Borders::ALL).title(" Swap "))
        .gauge_style(Style::default().fg(Color::Magenta))
        .ratio(swap_ratio.clamp(0.0, 1.0))
        .label(format!(
            "{:.2} / {:.2} GB ({:.1}%)",
            bytes_to_gb(used_swap),
            bytes_to_gb(total_swap),
            swap_ratio * 100.0
        ));
    frame.render_widget(swap_gauge, mid_row[0]);

    let net_text = format!(
        " RX: {} | TX: {}  (Tong: {:.2} / {:.2} GB) ",
        format_rate(net.rx_rate),
        format_rate(net.tx_rate),
        bytes_to_gb(net.total_rx),
        bytes_to_gb(net.total_tx)
    );
    let net_panel = Paragraph::new(net_text)
        .style(Style::default().fg(Color::LightBlue))
        .block(Block::default().borders(Borders::ALL).title(" Network "));
    frame.render_widget(net_panel, mid_row[1]);

    // 4. [M] Biểu đồ cột CPU từng nhân
    let bars: Vec<Bar> = sys
        .cpus()
        .iter()
        .enumerate()
        .map(|(idx, cpu)| {
            let val = cpu.cpu_usage().clamp(0.0, 100.0).round() as u64;
            Bar::default()
                .value(val)
                .label(Line::from(format!("C{idx}")))
                .text_value(format!("{val}%"))
        })
        .collect();

    let cpu_chart = BarChart::default()
        .block(
            Block::default()
                .borders(Borders::ALL)
                .title(format!(" CPU Cores ({}) ", bars.len())),
        )
        .data(BarGroup::default().bars(&bars))
        .bar_width(4)
        .bar_gap(1)
        .max(100)
        .bar_style(Style::default().fg(Color::Green))
        .value_style(Style::default().fg(Color::Black).bg(Color::Green).bold());
    frame.render_widget(cpu_chart, chunks[3]);

    // 5. Bảng danh sách tiến trình (có hiển thị bộ lọc đang áp dụng)
    let sort_label = match sort_by {
        SortBy::Cpu => "CPU desc",
        SortBy::Memory => "RAM desc",
    };
    let table_title = if search_query.trim().is_empty() {
        format!(" Processes (Top {} | Sort: {sort_label}) ", procs.len())
    } else {
        format!(
            " Processes (Top {} | Sort: {sort_label} | Filter: '{}') ",
            procs.len(),
            search_query.trim()
        )
    };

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
        Constraint::Length(9),
        Constraint::Min(24),
        Constraint::Length(10),
        Constraint::Length(12),
    ];

    let table = Table::new(rows, widths)
        .header(header_row)
        .block(Block::default().borders(Borders::ALL).title(table_title))
        .row_highlight_style(Style::default().bg(Color::DarkGray).fg(Color::White).bold())
        .highlight_symbol(">> ");

    frame.render_stateful_widget(table, chunks[4], table_state);
}

fn main() -> io::Result<()> {
    let mut terminal = ratatui::init();
    let mut sys = System::new_all();
    let mut networks = Networks::new_with_refreshed_list();
    let mut net_stats = NetStats::default();

    let mut sort_by = SortBy::Cpu;
    let mut search_mode = false;
    let mut search_query = String::new();
    let mut procs = collect_processes(&sys, sort_by, &search_query);
    let mut table_state = TableState::default();
    clamp_selection(&mut table_state, procs.len());
    let mut status_msg = String::new();

    let tick_rate = Duration::from_millis(500);
    let mut last_tick = Instant::now();

    loop {
        terminal.draw(|frame| {
            draw_ui(
                frame,
                &sys,
                &net_stats,
                &procs,
                &mut table_state,
                sort_by,
                search_mode,
                &search_query,
                &status_msg,
            );
        })?;

        let timeout = tick_rate.saturating_sub(last_tick.elapsed());
        if event::poll(timeout)? {
            if let Event::Key(key) = event::read()? {
                if key.kind == KeyEventKind::Press {
                    if search_mode {
                        match key.code {
                            KeyCode::Enter => {
                                search_mode = false;
                            }
                            KeyCode::Esc => {
                                search_mode = false;
                                search_query.clear();
                                procs = collect_processes(&sys, sort_by, &search_query);
                                clamp_selection(&mut table_state, procs.len());
                            }
                            KeyCode::Backspace => {
                                search_query.pop();
                                procs = collect_processes(&sys, sort_by, &search_query);
                                clamp_selection(&mut table_state, procs.len());
                            }
                            KeyCode::Char(ch) => {
                                search_query.push(ch);
                                procs = collect_processes(&sys, sort_by, &search_query);
                                clamp_selection(&mut table_state, procs.len());
                            }
                            _ => {}
                        }
                    } else {
                        match key.code {
                            KeyCode::Char('q') => break,
                            KeyCode::Char('/') => {
                                search_mode = true;
                                status_msg.clear();
                            }
                            KeyCode::Esc => {
                                if !search_query.is_empty() {
                                    search_query.clear();
                                    procs = collect_processes(&sys, sort_by, &search_query);
                                    clamp_selection(&mut table_state, procs.len());
                                    status_msg = "Da xoa bo loc".to_string();
                                }
                            }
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
                                procs = collect_processes(&sys, sort_by, &search_query);
                                clamp_selection(&mut table_state, procs.len());
                                status_msg = "Sap xep theo CPU".to_string();
                            }
                            KeyCode::Char('m') => {
                                sort_by = SortBy::Memory;
                                procs = collect_processes(&sys, sort_by, &search_query);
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
                                    sys.refresh_processes(ProcessesToUpdate::All, true);
                                    procs = collect_processes(&sys, sort_by, &search_query);
                                    clamp_selection(&mut table_state, procs.len());
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }
        }

        let elapsed = last_tick.elapsed();
        if elapsed >= tick_rate {
            let secs = elapsed.as_secs_f64().max(0.001);
            sys.refresh_cpu_usage();
            sys.refresh_memory();
            sys.refresh_processes(ProcessesToUpdate::All, true);
            networks.refresh(true);

            let mut rx_delta = 0_u64;
            let mut tx_delta = 0_u64;
            let mut total_rx = 0_u64;
            let mut total_tx = 0_u64;
            for (_iface, data) in &networks {
                rx_delta = rx_delta.saturating_add(data.received());
                tx_delta = tx_delta.saturating_add(data.transmitted());
                total_rx = total_rx.saturating_add(data.total_received());
                total_tx = total_tx.saturating_add(data.total_transmitted());
            }
            net_stats = NetStats {
                rx_rate: rx_delta as f64 / secs,
                tx_rate: tx_delta as f64 / secs,
                total_rx,
                total_tx,
            };

            procs = collect_processes(&sys, sort_by, &search_query);
            clamp_selection(&mut table_state, procs.len());
            last_tick = Instant::now();
        }
    }

    ratatui::restore();
    Ok(())
}

// 2. Chạy và kiểm tra
// PowerShell

// cargo run
// Phóng rộng cửa sổ terminal để thấy đủ các cột C0, C1, ... trong khung CPU Cores (nếu máy có nhiều luồng hơn chiều ngang cửa sổ, các cột phía sau sẽ được cắt gọn theo mép phải).

// Nhấn / rồi gõ code hoặc explorer (hoặc một số PID), nhấn Enter để giữ danh sách lọc, và nhấn Esc để trả lại toàn bộ danh sách.

// Mở thử một tab trình duyệt hoặc tải file nhẹ để thấy chỉ số RX / TX trong ô Network nhảy số.

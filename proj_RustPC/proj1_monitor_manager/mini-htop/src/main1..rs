// --- 1. IMPORT CÁC THƯ VIỆN CẦN THIẾT ---
use crossterm::event::{self, Event, KeyCode}; // Đọc sự kiện bàn phím trong terminal (không cần nhấn Enter)
use ratatui::{
    layout::{Constraint, Direction, Layout}, // Chia bố cục màn hình theo chiều dọc/ngang và kích thước từng khung
    style::{Color, Style, Stylize},          // Màu sắc, in đậm (.bold()), kiểu chữ cho widget
    widgets::{Block, Borders, Gauge, Paragraph}, // Block/Borders: khung viền; Gauge: thanh phần trăm; Paragraph: đoạn chữ
    Frame, // Đại diện cho 1 khung hình (canvas) để vẽ giao diện lên đó
};
use std::io; // Kiểu io::Result<()> để trả lỗi vào/ra của terminal
use std::time::{Duration, Instant}; // Duration: khoảng thời gian (500ms); Instant: mốc thời gian để đo nhịp
use sysinfo::System; // Struct chính của crate sysinfo để lấy CPU, RAM, Swap, Process...

// --- 2. HÀM TIỆN ÍCH ---

// Đổi đơn vị từ Byte sang Gigabyte (1 GB = 1024^3 = 1,073,741,824 bytes)
fn bytes_to_gb(bytes: u64) -> f64 {
    bytes as f64 / 1_073_741_824.0
}

// --- 3. HÀM VẼ GIAO DIỆN CHO MỖI KHUNG HÌNH ---

// Hàm này được gọi liên tục trong vòng lặp để vẽ lại toàn bộ màn hình terminal
fn draw_ui(frame: &mut Frame, sys: &System) {
    // Chia toàn bộ vùng hiển thị của terminal (frame.area()) thành 5 khung xếp dọc
    let chunks = Layout::default()
        .direction(Direction::Vertical) // Xếp từ trên xuống dưới
        .margin(1) // Chừa lề 1 ký tự xung quanh viền màn hình cho thoáng
        .constraints([
            Constraint::Length(3), // chunks[0]: cao đúng 3 dòng -> Tiêu đề
            Constraint::Length(3), // chunks[1]: cao đúng 3 dòng -> Thanh CPU
            Constraint::Length(3), // chunks[2]: cao đúng 3 dòng -> Thanh RAM
            Constraint::Length(3), // chunks[3]: cao đúng 3 dòng -> Thanh Swap
            Constraint::Min(0), // chunks[4]: phần diện tích còn dư (dành cho bảng Process ở Bước 2)
        ])
        .split(frame.area()); // Thực hiện cắt khung và trả về mảng tọa độ `chunks`

    // 1. Vẽ thanh tiêu đề ở chunks[0]
    let header = Paragraph::new(" mini-htop (RustPC) — Bam 'q' de thoat ")
        .bold() // In đậm chữ
        .style(Style::default().fg(Color::Cyan)) // Đổi màu chữ sang xanh Cyan
        .block(
            Block::default()
                .borders(Borders::ALL) // Vẽ đủ 4 cạnh viền xung quanh
                .title(" System Monitor "), // Tiêu đề nằm trên cạnh trên của khung
        );
    frame.render_widget(header, chunks[0]); // Đổ widget `header` vào đúng vị trí `chunks[0]`

    // 2. Vẽ thanh đo CPU tổng (%) ở chunks[1]
    let cpu_usage = sys.global_cpu_usage(); // Lấy % sử dụng CPU trung bình toàn bộ các nhân (kiểu f32)
    let cpu_gauge = Gauge::default()
        .block(Block::default().borders(Borders::ALL).title(" CPU Usage "))
        .gauge_style(Style::default().fg(Color::Green)) // Màu thanh tiến trình là xanh lá
        .percent(cpu_usage.clamp(0.0, 100.0) as u16) // Ép giá trị nằm trong [0, 100] rồi đổi sang u16
        .label(format!("{cpu_usage:.1}%")); // Chữ hiển thị đè giữa thanh (làm tròn 1 chữ số thập phân)
    frame.render_widget(cpu_gauge, chunks[1]);

    // 3. Vẽ thanh đo RAM ở chunks[2]
    let used_mem = sys.used_memory(); // Lượng RAM đang dùng (bytes)
    let total_mem = sys.total_memory().max(1); // Tổng RAM của máy; .max(1) để chắc chắn không bao giờ chia cho 0
    let mem_ratio = used_mem as f64 / total_mem as f64; // Tỉ lệ từ 0.0 đến 1.0
    let ram_gauge = Gauge::default()
        .block(
            Block::default()
                .borders(Borders::ALL)
                .title(" Memory (RAM) "),
        )
        .gauge_style(Style::default().fg(Color::Yellow))
        .ratio(mem_ratio.clamp(0.0, 1.0)) // Dùng .ratio() (0.0..=1.0) thay vì .percent() cho mượt hơn
        .label(format!(
            "{:.2} GB / {:.2} GB ({:.1}%)",
            bytes_to_gb(used_mem),
            bytes_to_gb(total_mem),
            mem_ratio * 100.0
        ));
    frame.render_widget(ram_gauge, chunks[2]);

    // 4. Vẽ thanh đo Swap (bộ nhớ ảo trên ổ đĩa) ở chunks[3]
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
}

// --- 4. HÀM MAIN: VÒNG LẶP SỰ KIỆN (EVENT LOOP) ---
fn main() -> io::Result<()> {
    // Bật chế độ TUI toàn màn hình (Raw Mode + Alternate Screen) và ẩn con trỏ nhấp nháy
    let mut terminal = ratatui::init();

    // Khởi tạo đối tượng đọc thông số hệ thống và quét dữ liệu lần đầu
    let mut sys = System::new_all();
    let tick_rate = Duration::from_millis(500); // Chu kỳ làm mới dữ liệu: 500ms (2 lần/giây)
    let mut last_tick = Instant::now(); // Lưu mốc thời gian của lần cập nhật gần nhất

    // Vòng lặp chính của ứng dụng TUI (chạy liên tục đến khi bấm 'q')
    loop {
        // 1. Vẽ giao diện hiện tại lên màn hình terminal
        terminal.draw(|frame| draw_ui(frame, &sys))?;

        // 2. Tính thời gian còn lại trước khi đến nhịp cập nhật 500ms tiếp theo
        // `saturating_sub` đảm bảo không bị lỗi tràn số âm nếu thời gian trôi qua > 500ms
        let timeout = tick_rate.saturating_sub(last_tick.elapsed());

        // 3. Chờ sự kiện bàn phím tối đa trong khoảng `timeout` (không đốt 100% CPU như vòng lặp rỗng)
        if event::poll(timeout)? {
            // Nếu có sự kiện thật -> đọc sự kiện đó ra
            if let Event::Key(key) = event::read()? {
                // Nếu phím bấm là chữ 'q' -> thoát khỏi vòng lặp
                if key.code == KeyCode::Char('q') {
                    break;
                }
            }
        }

        // 4. Nếu đã đủ 500ms kể từ lần quét trước -> cập nhật lại số liệu CPU và RAM
        if last_tick.elapsed() >= tick_rate {
            sys.refresh_cpu_usage();
            sys.refresh_memory();
            last_tick = Instant::now(); // Đặt lại mốc đồng hồ
        }
    }

    // BẮT BUỘC: Trả terminal về trạng thái bình thường (hiện lại con trỏ, thoát Alternate Screen)
    ratatui::restore();
    Ok(())
}

// 4. Chạy và kiểm tra
// PowerShell

// cargo run
// Màn hình PowerShell sẽ chuyển sang giao diện TUI hiển thị 3 thanh đo CPU, RAM, Swap nhảy số trực tiếp mỗi 0.5 giây.

// Bấm phím q để thoát sạch sẽ về lại dấu nhắc PowerShell.

// Sang Bước 3 (bước cuối của clipboard-vault): Giao diện TUI tìm kiếm & copy tức thì (ratatui + crossterm) chạy song song luồng Watcher ngầm.

// Các nâng cấp mới:

// Bật chế độ WAL (PRAGMA journal_mode=WAL) cho SQLite để luồng Watcher ngầm và giao diện TUI đọc/ghi song song mượt mà không bị lỗi khóa DB.

// Chia sẻ last_seen qua Arc<Mutex<Option<String>>> giữa TUI và Watcher để khi bạn bấm Enter copy lại mục cũ từ TUI, Watcher không ghi trùng thêm 1 bản ghi mới.

// Giao diện TUI chia 2 cột: bên trái là danh sách lịch sử (tự cập nhật mỗi 0.5s khi bạn Ctrl+C ở cửa sổ khác), bên phải là khung Preview xem đầy đủ nội dung nhiều dòng.

// Phím tắt trong TUI: Up/Down chọn mục | Enter copy ngay vào clipboard | / tìm kiếm trực tiếp | p ghim/bỏ ghim | d xóa | q thoát.

use arboard::Clipboard;
use crossterm::event::{self, Event, KeyCode, KeyEventKind}; // [M] Đọc phím tắt cho TUI
use ratatui::{
    layout::{Constraint, Direction, Layout},
    style::{Color, Style, Stylize},
    widgets::{Block, Borders, List, ListItem, ListState, Paragraph, Wrap},
    Frame,
}; // [M] Các widget vẽ giao diện TUI 2 cột
use rusqlite::{params, Connection};
use std::env;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
}; // [M] Đồng bộ cờ dừng (stop) và `last_seen` giữa TUI và luồng Watcher ngầm
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const DB_PATH: &str = "clipboard_vault.db";
const MAX_CLIP_CHARS: usize = 10_000;
const MAX_UNPINNED_CLIPS: i64 = 200;

// [M] Struct đại diện cho 1 bản ghi hiển thị trong TUI
struct ClipItem {
    id: i64,
    content: String,
    copied_at: i64,
    pinned: bool,
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

fn init_db() -> rusqlite::Result<Connection> {
    let conn = Connection::open(DB_PATH)?;
    // [M] Bật WAL mode + busy_timeout để 2 luồng (TUI + Watcher) đọc/ghi SQLite song song không bị khóa
    conn.busy_timeout(Duration::from_secs(2))?;
    conn.pragma_update(None, "journal_mode", "WAL")?;

    conn.execute(
        "CREATE TABLE IF NOT EXISTS clips (
            id        INTEGER PRIMARY KEY AUTOINCREMENT,
            content   TEXT NOT NULL,
            copied_at INTEGER NOT NULL,
            pinned    INTEGER NOT NULL DEFAULT 0
        )",
        [],
    )?;

    let has_pinned = {
        let mut stmt = conn.prepare("PRAGMA table_info(clips)")?;
        let names: Vec<String> = stmt
            .query_map([], |row| row.get::<_, String>(1))?
            .collect::<rusqlite::Result<_>>()?;
        names.iter().any(|name| name == "pinned")
    };
    if !has_pinned {
        conn.execute(
            "ALTER TABLE clips ADD COLUMN pinned INTEGER NOT NULL DEFAULT 0",
            [],
        )?;
    }

    Ok(conn)
}

fn latest_clip(conn: &Connection) -> rusqlite::Result<Option<String>> {
    let mut stmt = conn.prepare("SELECT content FROM clips ORDER BY id DESC LIMIT 1")?;
    let mut rows = stmt.query([])?;
    if let Some(row) = rows.next()? {
        let content: String = row.get(0)?;
        return Ok(Some(content));
    }
    Ok(None)
}

fn preview_text(text: &str, max_chars: usize) -> String {
    let single_line = text.replace(['\r', '\n', '\t'], " ");
    let mut chars = single_line.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{head}...")
    } else {
        head
    }
}

fn escape_like(input: &str) -> String {
    input
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

fn clear_old_clips(conn: &Connection, keep: i64) -> rusqlite::Result<usize> {
    let safe_keep = keep.max(0);
    conn.execute(
        "DELETE FROM clips
         WHERE pinned = 0
           AND id NOT IN (
               SELECT id FROM clips
               WHERE pinned = 0
               ORDER BY id DESC
               LIMIT ?1
           )",
        [safe_keep],
    )
}

// [M] Truy vấn danh sách ClipItem dùng chung cho TUI (có hỗ trợ lọc từ khóa)
fn fetch_clips(conn: &Connection, keyword: &str, limit: i64) -> rusqlite::Result<Vec<ClipItem>> {
    let kw = keyword.trim();
    if kw.is_empty() {
        let mut stmt = conn.prepare(
            "SELECT id, content, copied_at, pinned
             FROM clips
             ORDER BY pinned DESC, id DESC
             LIMIT ?1",
        )?;
        let rows = stmt.query_map([limit], |row| {
            Ok(ClipItem {
                id: row.get(0)?,
                content: row.get(1)?,
                copied_at: row.get(2)?,
                pinned: row.get::<_, i64>(3)? != 0,
            })
        })?;
        rows.collect()
    } else {
        let pattern = format!("%{}%", escape_like(kw));
        let mut stmt = conn.prepare(
            r"SELECT id, content, copied_at, pinned
              FROM clips
              WHERE content LIKE ?1 ESCAPE '\'
              ORDER BY pinned DESC, id DESC
              LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![pattern, limit], |row| {
            Ok(ClipItem {
                id: row.get(0)?,
                content: row.get(1)?,
                copied_at: row.get(2)?,
                pinned: row.get::<_, i64>(3)? != 0,
            })
        })?;
        rows.collect()
    }
}

fn watch_clipboard(conn: &Connection) -> Result<(), Box<dyn std::error::Error>> {
    let mut clipboard = Clipboard::new()?;
    let mut last_seen = latest_clip(conn)?;

    println!("[clipboard-vault] Dang theo doi clipboard (gioi han {MAX_CLIP_CHARS} ky tu/muc)...");

    loop {
        if let Ok(text) = clipboard.get_text() {
            let is_new = last_seen.as_deref() != Some(text.as_str());
            if !text.trim().is_empty() && is_new {
                let char_len = text.chars().count();
                if char_len > MAX_CLIP_CHARS {
                    println!(
                        "[Bo qua] Noi dung dai {char_len} ky tu (vuot gioi han {MAX_CLIP_CHARS})."
                    );
                    last_seen = Some(text);
                } else {
                    let ts = now_secs();
                    conn.execute(
                        "INSERT INTO clips (content, copied_at, pinned) VALUES (?1, ?2, 0)",
                        params![text, ts],
                    )?;
                    let id = conn.last_insert_rowid();
                    let pruned = clear_old_clips(conn, MAX_UNPINNED_CLIPS)?;
                    println!(
                        "[Da luu #{id}] ({char_len} ky tu) {}",
                        preview_text(&text, 70)
                    );
                    if pruned > 0 {
                        println!("[Tu don] Da xoa {pruned} muc cu chua ghim.");
                    }
                    last_seen = Some(text);
                }
            }
        }

        thread::sleep(Duration::from_millis(400));
    }
}

fn print_history(conn: &Connection, limit: i64) -> rusqlite::Result<()> {
    let items = fetch_clips(conn, "", limit)?;
    if items.is_empty() {
        println!("Chua co ban ghi nao trong {DB_PATH}.");
        return Ok(());
    }
    for item in items {
        let tag = if item.pinned { "[PIN] " } else { "" };
        println!(
            "#{:<4} [{}] {}{}",
            item.id,
            item.copied_at,
            tag,
            preview_text(&item.content, 75)
        );
    }
    Ok(())
}

fn search_clips(conn: &Connection, keyword: &str) -> rusqlite::Result<()> {
    let items = fetch_clips(conn, keyword, 30)?;
    if items.is_empty() {
        println!("Khong tim thay ban ghi nao khop tu khoa '{keyword}'.");
        return Ok(());
    }
    for item in items {
        let tag = if item.pinned { "[PIN] " } else { "" };
        println!(
            "#{:<4} [{}] {}{}",
            item.id,
            item.copied_at,
            tag,
            preview_text(&item.content, 75)
        );
    }
    Ok(())
}

fn set_pinned(conn: &Connection, id: i64, pinned: bool) -> rusqlite::Result<()> {
    let flag: i64 = if pinned { 1 } else { 0 };
    let changed = conn.execute(
        "UPDATE clips SET pinned = ?1 WHERE id = ?2",
        params![flag, id],
    )?;
    if changed == 0 {
        eprintln!("Khong tim thay ban ghi #{id}.");
    } else if pinned {
        println!("Da ghim #{id} (duoc giu lai khi don muc cu).");
    } else {
        println!("Da bo ghim #{id}.");
    }
    Ok(())
}

fn delete_by_id(conn: &Connection, id: i64) -> rusqlite::Result<()> {
    let changed = conn.execute("DELETE FROM clips WHERE id = ?1", [id])?;
    if changed == 0 {
        eprintln!("Khong tim thay ban ghi #{id}.");
    } else {
        println!("Da xoa ban ghi #{id}.");
    }
    Ok(())
}

fn copy_by_id(conn: &Connection, id: i64) -> Result<(), Box<dyn std::error::Error>> {
    let mut stmt = conn.prepare("SELECT content FROM clips WHERE id = ?1")?;
    let mut rows = stmt.query([id])?;

    let Some(row) = rows.next()? else {
        eprintln!("Khong tim thay ban ghi #{id}.");
        return Ok(());
    };

    let content: String = row.get(0)?;
    let mut clipboard = Clipboard::new()?;
    clipboard.set_text(&content)?;
    println!("Da copy lai #{id}: {}", preview_text(&content, 70));
    Ok(())
}

// [M] Giữ chỉ số dòng đang chọn luôn hợp lệ khi danh sách thay đổi
fn clamp_list_selection(state: &mut ListState, len: usize) {
    if len == 0 {
        state.select(None);
        return;
    }
    let idx = state.selected().unwrap_or(0).min(len - 1);
    state.select(Some(idx));
}

// [M] Hàm vẽ giao diện TUI 2 cột (trái: danh sách, phải: preview đầy đủ)
fn draw_tui(
    frame: &mut Frame,
    clips: &[ClipItem],
    list_state: &mut ListState,
    search_mode: bool,
    search_query: &str,
    status_msg: &str,
) {
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .margin(1)
        .constraints([
            Constraint::Length(3), // Thanh tiêu đề / ô tìm kiếm
            Constraint::Min(6),    // Vùng chính chia 2 cột
        ])
        .split(frame.area());

    let (header_text, header_title, header_color) = if search_mode {
        (
            format!(" /{search_query}_   (Enter: giu loc | Esc: xoa loc) "),
            " Search Clipboard History ",
            Color::Yellow,
        )
    } else if !status_msg.is_empty() {
        (
            format!(" {status_msg}  (Enter: copy | /: tim | p: pin | d: xoa | q: thoat) "),
            " clipboard-vault TUI (Watcher ON) ",
            Color::Green,
        )
    } else {
        (
            " Up/Down: chon | Enter: copy | /: tim | Esc: xoa loc | p: pin | d: xoa | q: thoat "
                .to_string(),
            " clipboard-vault TUI (Watcher ON) ",
            Color::Cyan,
        )
    };
    let header = Paragraph::new(header_text)
        .bold()
        .style(Style::default().fg(header_color))
        .block(Block::default().borders(Borders::ALL).title(header_title));
    frame.render_widget(header, rows[0]);

    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(48), Constraint::Percentage(52)])
        .split(rows[1]);

    // Cột trái: Danh sách lịch sử clipboard
    let list_items: Vec<ListItem> = clips
        .iter()
        .map(|c| {
            let tag = if c.pinned { "[PIN] " } else { "" };
            let line = format!("#{} {}{}", c.id, tag, preview_text(&c.content, 48));
            ListItem::new(line)
        })
        .collect();

    let list_title = if search_query.trim().is_empty() {
        format!(" History ({}) ", clips.len())
    } else {
        format!(
            " History ({} | Filter: '{}') ",
            clips.len(),
            search_query.trim()
        )
    };

    let list = List::new(list_items)
        .block(Block::default().borders(Borders::ALL).title(list_title))
        .highlight_style(Style::default().bg(Color::DarkGray).fg(Color::White).bold())
        .highlight_symbol(">> ");
    frame.render_stateful_widget(list, cols[0], list_state);

    // Cột phải: Xem trước toàn bộ nội dung của mục đang chọn
    let (preview_title, preview_body) = match list_state.selected().and_then(|i| clips.get(i)) {
        Some(item) => (
            format!(
                " Preview #{} ({} ky tu{}) ",
                item.id,
                item.content.chars().count(),
                if item.pinned { " | PINNED" } else { "" }
            ),
            item.content.as_str(),
        ),
        None => (" Preview ".to_string(), "Chua co muc nao de hien thi."),
    };
    let preview = Paragraph::new(preview_body)
        .wrap(Wrap { trim: false })
        .block(Block::default().borders(Borders::ALL).title(preview_title));
    frame.render_widget(preview, cols[1]);
}

// [M] Chạy TUI song song với luồng Watcher ngầm
fn run_tui(conn: &Connection) -> Result<(), Box<dyn std::error::Error>> {
    let stop_flag = Arc::new(AtomicBool::new(false));
    let shared_last_seen = Arc::new(Mutex::new(latest_clip(conn)?));

    // Khởi chạy luồng Watcher ngầm với 1 kết nối SQLite riêng
    let watcher_stop = Arc::clone(&stop_flag);
    let watcher_last_seen = Arc::clone(&shared_last_seen);
    let watcher_handle = thread::spawn(move || {
        let Ok(w_conn) = init_db() else { return };
        let Ok(mut clipboard) = Clipboard::new() else {
            return;
        };

        while !watcher_stop.load(Ordering::Relaxed) {
            if let Ok(text) = clipboard.get_text() {
                let mut guard = watcher_last_seen.lock().unwrap();
                let is_new = guard.as_deref() != Some(text.as_str());
                if !text.trim().is_empty() && is_new {
                    let char_len = text.chars().count();
                    if char_len <= MAX_CLIP_CHARS {
                        let _ = w_conn.execute(
                            "INSERT INTO clips (content, copied_at, pinned) VALUES (?1, ?2, 0)",
                            params![text, now_secs()],
                        );
                        let _ = clear_old_clips(&w_conn, MAX_UNPINNED_CLIPS);
                    }
                    *guard = Some(text);
                }
            }
            thread::sleep(Duration::from_millis(400));
        }
    });

    let mut terminal = ratatui::init();
    let mut clipboard = Clipboard::new()?;
    let mut search_mode = false;
    let mut search_query = String::new();
    let mut clips = fetch_clips(conn, &search_query, 100)?;
    let mut list_state = ListState::default();
    clamp_list_selection(&mut list_state, clips.len());
    let mut status_msg = String::new();

    let tick_rate = Duration::from_millis(500);
    let mut last_tick = Instant::now();

    let tui_result: Result<(), Box<dyn std::error::Error>> = (|| {
        loop {
            terminal.draw(|frame| {
                draw_tui(
                    frame,
                    &clips,
                    &mut list_state,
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
                                KeyCode::Enter => search_mode = false,
                                KeyCode::Esc => {
                                    search_mode = false;
                                    search_query.clear();
                                    clips = fetch_clips(conn, &search_query, 100)?;
                                    clamp_list_selection(&mut list_state, clips.len());
                                }
                                KeyCode::Backspace => {
                                    search_query.pop();
                                    clips = fetch_clips(conn, &search_query, 100)?;
                                    clamp_list_selection(&mut list_state, clips.len());
                                }
                                KeyCode::Char(ch) => {
                                    search_query.push(ch);
                                    clips = fetch_clips(conn, &search_query, 100)?;
                                    clamp_list_selection(&mut list_state, clips.len());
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
                                        clips = fetch_clips(conn, &search_query, 100)?;
                                        clamp_list_selection(&mut list_state, clips.len());
                                        status_msg = "Da xoa bo loc".to_string();
                                    }
                                }
                                KeyCode::Down => {
                                    if !clips.is_empty() {
                                        let next = list_state
                                            .selected()
                                            .map_or(0, |i| (i + 1).min(clips.len() - 1));
                                        list_state.select(Some(next));
                                    }
                                }
                                KeyCode::Up => {
                                    if !clips.is_empty() {
                                        let prev = list_state
                                            .selected()
                                            .map_or(0, |i| i.saturating_sub(1));
                                        list_state.select(Some(prev));
                                    }
                                }
                                KeyCode::Enter => {
                                    if let Some(item) =
                                        list_state.selected().and_then(|i| clips.get(i))
                                    {
                                        // Cập nhật shared_last_seen trước khi set_text để Watcher không lưu trùng
                                        *shared_last_seen.lock().unwrap() =
                                            Some(item.content.clone());
                                        clipboard.set_text(&item.content)?;
                                        status_msg = format!("Da copy #{} vao clipboard!", item.id);
                                    }
                                }
                                KeyCode::Char('p') => {
                                    if let Some(item) =
                                        list_state.selected().and_then(|i| clips.get(i))
                                    {
                                        let next_pin = !item.pinned;
                                        let flag: i64 = if next_pin { 1 } else { 0 };
                                        conn.execute(
                                            "UPDATE clips SET pinned = ?1 WHERE id = ?2",
                                            params![flag, item.id],
                                        )?;
                                        status_msg = if next_pin {
                                            format!("Da ghim #{}", item.id)
                                        } else {
                                            format!("Da bo ghim #{}", item.id)
                                        };
                                        clips = fetch_clips(conn, &search_query, 100)?;
                                        clamp_list_selection(&mut list_state, clips.len());
                                    }
                                }
                                KeyCode::Char('d') => {
                                    if let Some(item) =
                                        list_state.selected().and_then(|i| clips.get(i))
                                    {
                                        let id = item.id;
                                        conn.execute("DELETE FROM clips WHERE id = ?1", [id])?;
                                        status_msg = format!("Da xoa #{id}");
                                        clips = fetch_clips(conn, &search_query, 100)?;
                                        clamp_list_selection(&mut list_state, clips.len());
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                }
            }

            if last_tick.elapsed() >= tick_rate {
                clips = fetch_clips(conn, &search_query, 100)?;
                clamp_list_selection(&mut list_state, clips.len());
                last_tick = Instant::now();
            }
        }
        Ok(())
    })();

    // Tắt luồng Watcher và khôi phục terminal sạch sẽ
    stop_flag.store(true, Ordering::Relaxed);
    let _ = watcher_handle.join();
    ratatui::restore();
    tui_result
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let conn = init_db()?;
    let args: Vec<String> = env::args().collect();

    match args.get(1).map(String::as_str) {
        None | Some("tui") => run_tui(&conn)?, // [M] Mặc định chạy thẳng TUI kèm Watcher ngầm
        Some("watch") => watch_clipboard(&conn)?,
        Some("list") => {
            let limit = args
                .get(2)
                .and_then(|s| s.parse::<i64>().ok())
                .unwrap_or(15);
            print_history(&conn, limit)?;
        }
        Some("search") => {
            let keyword = args[2..].join(" ");
            if keyword.trim().is_empty() {
                eprintln!("Cach dung: cargo run -- search <tu khoa>");
                return Ok(());
            }
            search_clips(&conn, keyword.trim())?;
        }
        Some("pin") => {
            let Some(id) = args.get(2).and_then(|s| s.parse::<i64>().ok()) else {
                eprintln!("Cach dung: cargo run -- pin <id>");
                return Ok(());
            };
            set_pinned(&conn, id, true)?;
        }
        Some("unpin") => {
            let Some(id) = args.get(2).and_then(|s| s.parse::<i64>().ok()) else {
                eprintln!("Cach dung: cargo run -- unpin <id>");
                return Ok(());
            };
            set_pinned(&conn, id, false)?;
        }
        Some("delete") => {
            let Some(id) = args.get(2).and_then(|s| s.parse::<i64>().ok()) else {
                eprintln!("Cach dung: cargo run -- delete <id>");
                return Ok(());
            };
            delete_by_id(&conn, id)?;
        }
        Some("clear") => {
            let keep = args.get(2).and_then(|s| s.parse::<i64>().ok()).unwrap_or(0);
            let removed = clear_old_clips(&conn, keep)?;
            println!("Da xoa {removed} muc cu chua ghim (giu lai {keep} muc chua ghim moi nhat va toan bo muc [PIN]).");
        }
        Some("copy") => {
            let Some(id) = args.get(2).and_then(|s| s.parse::<i64>().ok()) else {
                eprintln!("Cach dung: cargo run -- copy <id>");
                return Ok(());
            };
            copy_by_id(&conn, id)?;
        }
        Some(other) => {
            eprintln!(
                "Lenh khong hop le: '{other}'. Ho tro: tui | watch | list [n] | search <tu khoa> | pin <id> | unpin <id> | delete <id> | clear [keep] | copy <id>"
            );
        }
    }

    Ok(())
}

// 3. Chạy và trải nghiệm
// PowerShell

// cargo run
// Thử copy một đoạn text mới ở trình duyệt/Notepad trong lúc TUI đang mở — mục mới sẽ tự hiện lên đầu danh sách bên trái sau chưa đầy 1 giây.

// Bấm / để lọc trực tiếp, p để ghim/bỏ ghim, Enter để nạp lại vào clipboard, d để xóa và q để thoát sạch.

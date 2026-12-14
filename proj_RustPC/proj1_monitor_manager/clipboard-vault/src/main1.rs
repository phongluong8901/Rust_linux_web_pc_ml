// --- 1. IMPORT CÁC THƯ VIỆN CẦN THIẾT ---
use arboard::Clipboard; // Đọc và ghi clipboard hệ điều hành
use rusqlite::{params, Connection}; // Kết nối SQLite, truyền tham số ?1/?2 chống SQL Injection
use std::env; // Đọc tham số dòng lệnh sau `cargo run -- ...`
use std::thread; // Cho luồng theo dõi ngủ giữa các nhịp quét
use std::time::{Duration, SystemTime, UNIX_EPOCH}; // Chu kỳ quét 400ms và dấu thời gian Unix (giây)

// Đường dẫn file SQLite lưu lịch sử clipboard ngay trong thư mục project
const DB_PATH: &str = "clipboard_vault.db";

// --- 2. HÀM TIỆN ÍCH & KHỞI TẠO CƠ SỞ DỮ LIỆU ---

// Lấy thời điểm hiện tại dạng số giây tính từ 1970-01-01
fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

// Mở file SQLite và tạo bảng `clips` nếu chạy lần đầu
fn init_db() -> rusqlite::Result<Connection> {
    let conn = Connection::open(DB_PATH)?; // Tự tạo file clipboard_vault.db nếu chưa có
    conn.execute(
        "CREATE TABLE IF NOT EXISTS clips (
            id        INTEGER PRIMARY KEY AUTOINCREMENT,
            content   TEXT NOT NULL,
            copied_at INTEGER NOT NULL
        )",
        [], // Không có tham số ràng buộc
    )?;
    Ok(conn)
}

// Đọc bản ghi mới nhất để tránh ghi trùng khi vừa khởi động lại chương trình
fn latest_clip(conn: &Connection) -> rusqlite::Result<Option<String>> {
    let mut stmt = conn.prepare("SELECT content FROM clips ORDER BY id DESC LIMIT 1")?;
    let mut rows = stmt.query([])?;
    if let Some(row) = rows.next()? {
        let content: String = row.get(0)?; // Lấy cột đầu tiên (content)
        return Ok(Some(content));
    }
    Ok(None)
}

// Rút gọn chuỗi dài thành 1 dòng để in log gọn trong terminal
fn preview_text(text: &str, max_chars: usize) -> String {
    let single_line = text.replace(['\r', '\n', '\t'], " "); // Gộp xuống dòng/tab thành khoảng trắng
    let mut chars = single_line.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{head}...") // Còn ký tự phía sau thì nối thêm "..."
    } else {
        head
    }
}

// --- 3. VÒNG LẶP CHẠY NGẦM THEO DÕI CTRL+C ---

fn watch_clipboard(conn: &Connection) -> Result<(), Box<dyn std::error::Error>> {
    let mut clipboard = Clipboard::new()?; // Mở tay cầm tới clipboard của OS
    let mut last_seen = latest_clip(conn)?; // Ghi nhớ bản ghi gần nhất đã lưu trong DB

    println!("[clipboard-vault] Dang theo doi clipboard -> luu vao {DB_PATH}");
    println!("[clipboard-vault] Thu boi den vai dong va bam Ctrl+C (Ctrl+C tai terminal de dung).");

    loop {
        // Ứng dụng khác có thể tạm giữ khóa clipboard trong vài ms lúc vừa copy,
        // nên nếu đọc lỗi thì bỏ qua nhịp này và thử lại ở nhịp kế tiếp.
        if let Ok(text) = clipboard.get_text() {
            let is_new = last_seen.as_deref() != Some(text.as_str());
            if !text.trim().is_empty() && is_new {
                let ts = now_secs();
                conn.execute(
                    "INSERT INTO clips (content, copied_at) VALUES (?1, ?2)",
                    params![text, ts], // Ràng buộc tham số an toàn
                )?;
                let id = conn.last_insert_rowid(); // Lấy ID tự tăng vừa chèn
                println!(
                    "[Da luu #{id}] ({} ky tu) {}",
                    text.chars().count(),
                    preview_text(&text, 70)
                );
                last_seen = Some(text); // Cập nhật mốc chống lưu trùng ở vòng sau
            }
        }

        thread::sleep(Duration::from_millis(400)); // Ngủ 400ms giữa các lần kiểm tra
    }
}

// --- 4. CÁC LỆNH XEM LẠI & COPY LẠI TỪ SQLITE ---

// In danh sách N bản ghi mới nhất
fn print_history(conn: &Connection, limit: i64) -> rusqlite::Result<()> {
    let mut stmt =
        conn.prepare("SELECT id, content, copied_at FROM clips ORDER BY id DESC LIMIT ?1")?;
    let rows = stmt.query_map([limit], |row| {
        Ok((
            row.get::<_, i64>(0)?,    // Cột 0: id
            row.get::<_, String>(1)?, // Cột 1: content
            row.get::<_, i64>(2)?,    // Cột 2: copied_at
        ))
    })?;

    let mut count = 0;
    for item in rows {
        let (id, content, ts) = item?;
        println!("#{id:<4} [{ts}] {}", preview_text(&content, 80));
        count += 1;
    }

    if count == 0 {
        println!("Chua co ban ghi nao trong {DB_PATH}.");
    }
    Ok(())
}

// Đọc nội dung theo ID từ SQLite rồi nạp ngược lại vào clipboard của OS
fn copy_by_id(conn: &Connection, id: i64) -> Result<(), Box<dyn std::error::Error>> {
    let mut stmt = conn.prepare("SELECT content FROM clips WHERE id = ?1")?;
    let mut rows = stmt.query([id])?;

    let Some(row) = rows.next()? else {
        eprintln!("Khong tim thay ban ghi #{id}.");
        return Ok(());
    };

    let content: String = row.get(0)?;
    let mut clipboard = Clipboard::new()?;
    clipboard.set_text(&content)?; // Ghi lại nội dung vào clipboard hệ thống
    println!("Da copy lai #{id}: {}", preview_text(&content, 70));
    Ok(())
}

// --- 5. HÀM MAIN ĐIỀU PHỐI LỆNH ---

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let conn = init_db()?;
    let args: Vec<String> = env::args().collect();

    // Không truyền tham số phụ -> chạy chế độ theo dõi clipboard
    match args.get(1).map(String::as_str) {
        None | Some("watch") => watch_clipboard(&conn)?,
        Some("list") => {
            let limit = args
                .get(2)
                .and_then(|s| s.parse::<i64>().ok())
                .unwrap_or(15);
            print_history(&conn, limit)?;
        }
        Some("copy") => {
            let Some(id) = args.get(2).and_then(|s| s.parse::<i64>().ok()) else {
                eprintln!("Cach dung: cargo run -- copy <id>");
                return Ok(());
            };
            copy_by_id(&conn, id)?;
        }
        Some(other) => {
            eprintln!("Lenh khong hop le: '{other}'. Ho tro: watch | list [n] | copy <id>");
        }
    }

    Ok(())
}

// 4. Chạy và kiểm tra
// Cửa sổ 1 — Bật watcher theo dõi clipboard:

// PowerShell

// cargo run
// Copy thử 2–3 đoạn text bất kỳ ở trình duyệt hoặc Notepad; mỗi lần copy mới sẽ in [Da luu #1] ..., [Da luu #2] ... (copy lại đúng đoạn vừa rồi sẽ không tạo dòng trùng).

// Cửa sổ 2 (cùng thư mục clipboard-vault) — Xem lịch sử và nạp lại mục #1:

// PowerShell

// cargo run -- list
// cargo run -- copy 1
// Get-Clipboard
// Trên Windows, dữ liệu sau set_text thường được OS giữ lại kể cả khi lệnh copy vừa thoát (khác với X11 trên Linux, nơi tiến trình phải giữ quyền sở hữu hoặc chờ ứng dụng khác đọc xong).

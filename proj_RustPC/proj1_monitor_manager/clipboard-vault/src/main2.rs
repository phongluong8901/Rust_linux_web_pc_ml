// Sang Bước 2 của clipboard-vault: bổ sung tìm kiếm từ khóa, ghim mục quan trọng (pin/unpin), xóa mục cũ (delete/clear) và giới hạn dung lượng nội dung lưu (tự bỏ qua đoạn copy quá dài và tự dọn bản ghi chưa ghim khi vượt ngưỡng).

use arboard::Clipboard;
use rusqlite::{params, Connection};
use std::env;
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const DB_PATH: &str = "clipboard_vault.db";
const MAX_CLIP_CHARS: usize = 10_000; // [M] Bỏ qua nội dung quá 10.000 ký tự
const MAX_UNPINNED_CLIPS: i64 = 200; // [M] Giữ tối đa 200 mục chưa ghim

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

fn init_db() -> rusqlite::Result<Connection> {
    let conn = Connection::open(DB_PATH)?;
    conn.execute(
        "CREATE TABLE IF NOT EXISTS clips (
            id        INTEGER PRIMARY KEY AUTOINCREMENT,
            content   TEXT NOT NULL,
            copied_at INTEGER NOT NULL,
            pinned    INTEGER NOT NULL DEFAULT 0
        )", // [M] Thêm cột pinned (0 = thường, 1 = đã ghim)
        [],
    )?;

    // [M] Tự nâng cấp DB cũ từ Bước 1 nếu chưa có cột `pinned`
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

// [M] Thoát ký tự đặc biệt (\, %, _) trước khi đưa vào câu LIKE của SQLite
fn escape_like(input: &str) -> String {
    input
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

// [M] Dọn các mục chưa ghim cũ hơn, chỉ giữ lại `keep` mục chưa ghim mới nhất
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

fn watch_clipboard(conn: &Connection) -> Result<(), Box<dyn std::error::Error>> {
    let mut clipboard = Clipboard::new()?;
    let mut last_seen = latest_clip(conn)?;

    println!("[clipboard-vault] Dang theo doi clipboard (gioi han {MAX_CLIP_CHARS} ky tu/muc)...");

    loop {
        if let Ok(text) = clipboard.get_text() {
            let is_new = last_seen.as_deref() != Some(text.as_str());
            if !text.trim().is_empty() && is_new {
                // [M] Kiểm tra giới hạn ký tự trước khi lưu
                let char_len = text.chars().count();
                if char_len > MAX_CLIP_CHARS {
                    println!(
                        "[Bo qua] Noi dung dai {char_len} ky tu (vuot gioi han {MAX_CLIP_CHARS})."
                    );
                    last_seen = Some(text);
                } else {
                    let ts = now_secs();
                    conn.execute(
                        "INSERT INTO clips (content, copied_at, pinned) VALUES (?1, ?2, 0)", // [M] Thêm pinned = 0
                        params![text, ts],
                    )?;
                    let id = conn.last_insert_rowid();
                    let pruned = clear_old_clips(conn, MAX_UNPINNED_CLIPS)?; // [M] Tự dọn nếu vượt 200 mục chưa ghim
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
    // [M] Lấy thêm cột `pinned` và đưa các mục đã ghim lên đầu danh sách
    let mut stmt = conn.prepare(
        "SELECT id, content, copied_at, pinned
         FROM clips
         ORDER BY pinned DESC, id DESC
         LIMIT ?1",
    )?;
    let rows = stmt.query_map([limit], |row| {
        Ok((
            row.get::<_, i64>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, i64>(2)?,
            row.get::<_, i64>(3)? != 0, // [M] Đọc cờ pinned
        ))
    })?;

    let mut count = 0;
    for item in rows {
        let (id, content, ts, pinned) = item?;
        let tag = if pinned { "[PIN] " } else { "" }; // [M] Gắn nhãn [PIN]
        println!("#{id:<4} [{ts}] {tag}{}", preview_text(&content, 75));
        count += 1;
    }

    if count == 0 {
        println!("Chua co ban ghi nao trong {DB_PATH}.");
    }
    Ok(())
}

// [M] Tìm kiếm bản ghi chứa từ khóa
fn search_clips(conn: &Connection, keyword: &str) -> rusqlite::Result<()> {
    let pattern = format!("%{}%", escape_like(keyword));
    let mut stmt = conn.prepare(
        r"SELECT id, content, copied_at, pinned
          FROM clips
          WHERE content LIKE ?1 ESCAPE '\'
          ORDER BY pinned DESC, id DESC
          LIMIT 30",
    )?;
    let rows = stmt.query_map([pattern], |row| {
        Ok((
            row.get::<_, i64>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, i64>(2)?,
            row.get::<_, i64>(3)? != 0,
        ))
    })?;

    let mut count = 0;
    for item in rows {
        let (id, content, ts, pinned) = item?;
        let tag = if pinned { "[PIN] " } else { "" };
        println!("#{id:<4} [{ts}] {tag}{}", preview_text(&content, 75));
        count += 1;
    }

    if count == 0 {
        println!("Khong tim thay ban ghi nao khop tu khoa '{keyword}'.");
    }
    Ok(())
}

// [M] Bật/tắt ghim cho bản ghi theo ID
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

// [M] Xóa hẳn 1 bản ghi theo ID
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

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let conn = init_db()?;
    let args: Vec<String> = env::args().collect();

    match args.get(1).map(String::as_str) {
        None | Some("watch") => watch_clipboard(&conn)?,
        Some("list") => {
            let limit = args
                .get(2)
                .and_then(|s| s.parse::<i64>().ok())
                .unwrap_or(15);
            print_history(&conn, limit)?;
        }
        // [M] Thêm các lệnh search, pin, unpin, delete, clear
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
                "Lenh khong hop le: '{other}'. Ho tro: watch | list [n] | search <tu khoa> | pin <id> | unpin <id> | delete <id> | clear [keep] | copy <id>"
            );
        }
    }

    Ok(())
}

// 2. Chạy và kiểm tra
// PowerShell

// cargo run -- list
// cargo run -- pin 1
// cargo run -- list
// cargo run -- search rust
// cargo run -- clear 2
// cargo run -- list
// Mục #1 có nhãn [PIN] sẽ nằm trên cùng và còn nguyên sau lệnh clear 2, trong khi các mục chưa ghim cũ hơn bị dọn bớt. Chạy lên xanh báo mình để sang

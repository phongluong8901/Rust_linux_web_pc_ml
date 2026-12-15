// Sang Bước 3 (bước cuối của tauri-note-app): bổ sung xuất/nhập file Markdown (.md) từ backend Rust, chế độ xem trước Markdown (Preview) và phím tắt nhanh (Ctrl+S lưu, Ctrl+N tạo mới).

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use std::fs; // [M] Tạo thư mục exports/ và ghi nội dung file .md ra đĩa
use std::path::PathBuf; // [M] Ghép đường dẫn file Markdown đầu ra
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};
use tauri::State;

const DB_FILE: &str = "notes.db";
const EXPORT_DIR: &str = "exports"; // [M] Thư mục chứa các file Markdown được xuất ra

#[derive(Serialize, Deserialize, Clone)]
struct Note {
    id: i64,
    title: String,
    content: String,
    tag: String,
    updated_at: i64,
}

struct AppState {
    db: Mutex<Connection>,
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

// [M] Chuyển tiêu đề ghi chú thành tên file hợp lệ trên Windows (thay ký tự cấm bằng '_')
fn sanitize_filename(title: &str) -> String {
    let cleaned: String = title
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            other => other,
        })
        .collect();
    let trimmed = cleaned.trim().trim_matches('.');
    if trimmed.is_empty() {
        "note".to_string()
    } else {
        trimmed.chars().take(60).collect()
    }
}

fn init_database(path: &str) -> Result<Connection, String> {
    let conn = Connection::open(path).map_err(|e| format!("Khong mo duoc SQLite '{path}': {e}"))?;
    conn.execute(
        "CREATE TABLE IF NOT EXISTS notes (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            title TEXT NOT NULL,
            content TEXT NOT NULL,
            tag TEXT NOT NULL DEFAULT '',
            updated_at INTEGER NOT NULL
        )",
        [],
    )
    .map_err(|e| format!("Loi tao bang SQLite: {e}"))?;
    Ok(conn)
}

#[tauri::command]
fn get_notes(query: Option<String>, state: State<'_, AppState>) -> Result<Vec<Note>, String> {
    let conn = state
        .db
        .lock()
        .map_err(|_| "Loi khoa Mutex DB".to_string())?;
    let kw = query.unwrap_or_default().trim().to_string();

    let mut stmt = conn
        .prepare(
            "SELECT id, title, content, tag, updated_at
             FROM notes
             WHERE (?1 = '' OR title LIKE '%' || ?1 || '%' OR content LIKE '%' || ?1 || '%' OR tag LIKE '%' || ?1 || '%')
             ORDER BY updated_at DESC, id DESC",
        )
        .map_err(|e| format!("Loi chuan bi truy van SQL: {e}"))?;

    let rows = stmt
        .query_map(params![kw], |row| {
            Ok(Note {
                id: row.get(0)?,
                title: row.get(1)?,
                content: row.get(2)?,
                tag: row.get(3)?,
                updated_at: row.get(4)?,
            })
        })
        .map_err(|e| format!("Loi doc du lieu SQL: {e}"))?;

    let mut notes = Vec::new();
    for item in rows {
        notes.push(item.map_err(|e| format!("Loi parse dong SQL: {e}"))?);
    }
    Ok(notes)
}

#[tauri::command]
fn save_note(
    id: Option<i64>,
    title: String,
    content: String,
    tag: String,
    state: State<'_, AppState>,
) -> Result<Note, String> {
    let clean_title = if title.trim().is_empty() {
        "Ghi chu khong tieu de".to_string()
    } else {
        title.trim().to_string()
    };
    let clean_tag = tag.trim().to_string();
    let ts_sec = now_secs();

    let conn = state
        .db
        .lock()
        .map_err(|_| "Loi khoa Mutex DB".to_string())?;

    let saved = if let Some(target_id) = id {
        let affected = conn
            .execute(
                "UPDATE notes SET title = ?1, content = ?2, tag = ?3, updated_at = ?4 WHERE id = ?5",
                params![clean_title, content, clean_tag, ts_sec, target_id],
            )
            .map_err(|e| format!("Loi UPDATE SQLite: {e}"))?;
        if affected == 0 {
            return Err(format!("Khong tim thay ghi chu ID {target_id}"));
        }
        Note {
            id: target_id,
            title: clean_title,
            content,
            tag: clean_tag,
            updated_at: ts_sec,
        }
    } else {
        conn.execute(
            "INSERT INTO notes (title, content, tag, updated_at) VALUES (?1, ?2, ?3, ?4)",
            params![clean_title, content, clean_tag, ts_sec],
        )
        .map_err(|e| format!("Loi INSERT SQLite: {e}"))?;
        let new_id = conn.last_insert_rowid();
        Note {
            id: new_id,
            title: clean_title,
            content,
            tag: clean_tag,
            updated_at: ts_sec,
        }
    };

    Ok(saved)
}

#[tauri::command]
fn delete_note(id: i64, state: State<'_, AppState>) -> Result<(), String> {
    let conn = state
        .db
        .lock()
        .map_err(|_| "Loi khoa Mutex DB".to_string())?;
    let affected = conn
        .execute("DELETE FROM notes WHERE id = ?1", params![id])
        .map_err(|e| format!("Loi DELETE SQLite: {e}"))?;
    if affected == 0 {
        return Err(format!("Khong tim thay ghi chu ID {id}"));
    }
    Ok(())
}

// [M] Xuất ghi chú theo ID thành file `.md` chuẩn trong thư mục `exports/`
#[tauri::command]
fn export_markdown(id: i64, state: State<'_, AppState>) -> Result<String, String> {
    let note = {
        let conn = state
            .db
            .lock()
            .map_err(|_| "Loi khoa Mutex DB".to_string())?;
        conn.query_row(
            "SELECT id, title, content, tag, updated_at FROM notes WHERE id = ?1",
            params![id],
            |row| {
                Ok(Note {
                    id: row.get(0)?,
                    title: row.get(1)?,
                    content: row.get(2)?,
                    tag: row.get(3)?,
                    updated_at: row.get(4)?,
                })
            },
        )
        .map_err(|e| format!("Khong tim thay ghi chu ID {id}: {e}"))?
    };

    fs::create_dir_all(EXPORT_DIR)
        .map_err(|e| format!("Khong tao duoc thu muc '{EXPORT_DIR}': {e}"))?;

    let filename = format!("{}_{}.md", note.id, sanitize_filename(&note.title));
    let mut path = PathBuf::from(EXPORT_DIR);
    path.push(filename);

    let tag_line = if note.tag.is_empty() {
        String::new()
    } else {
        format!("> Tag: `#{}`\n\n", note.tag)
    };
    let md_body = format!("# {}\n\n{}{}\n", note.title, tag_line, note.content);

    fs::write(&path, md_body).map_err(|e| format!("Loi ghi file Markdown: {e}"))?;

    Ok(path.to_string_lossy().into_owned())
}

fn main() {
    let conn = init_database(DB_FILE).expect("Khong the khoi tao co so du lieu SQLite");

    let app_state = AppState {
        db: Mutex::new(conn),
    };

    tauri::Builder::default()
        .manage(app_state)
        .invoke_handler(tauri::generate_handler![
            get_notes,
            save_note,
            delete_note,
            export_markdown // [M] Đăng ký lệnh xuất file Markdown cho WebView gọi
        ])
        .run(tauri::generate_context!())
        .expect("Loi nghiem trong khi chay ung dung Tauri");
}

// 3. Chạy và kiểm tra
// cargo run
// Bấm Ctrl+N, viết thử cú pháp Markdown (# Ke hoach, **quan trong**, `cargo build`, - Muc 1), bấm Ctrl+S để lưu, rồi bấm Xem truoc MD và Xuat .md (file sẽ nằm trong thư mục exports\).

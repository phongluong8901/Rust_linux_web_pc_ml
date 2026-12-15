// Sang Bước 2 của tauri-note-app: nâng cấp tầng lưu trữ từ file JSON sang cơ sở dữ liệu nhúng SQLite (rusqlite với feature bundled), bổ sung gắn nhãn (tag) cho từng ghi chú và ô tìm kiếm thời gian thực theo từ khóa/tag.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use rusqlite::{params, Connection}; // [M] Thư viện SQLite nhúng trực tiếp vào ứng dụng Rust
use serde::{Deserialize, Serialize};
use std::sync::Mutex; // [M] Bảo vệ kết nối SQLite `Connection` dùng chung giữa các command
use std::time::{SystemTime, UNIX_EPOCH};
use tauri::State;

const DB_FILE: &str = "notes.db"; // [M] File cơ sở dữ liệu SQLite cục bộ thay cho notes.json

#[derive(Serialize, Deserialize, Clone)]
struct Note {
    id: i64, // [M] Kiểu i64 khớp trực tiếp với INTEGER PRIMARY KEY AUTOINCREMENT của SQLite
    title: String,
    content: String,
    tag: String,     // [M] Nhãn phân loại ghi chú
    updated_at: i64, // [M] Kiểu i64 khớp cột INTEGER trong SQLite
}

struct AppState {
    db: Mutex<Connection>, // [M] Giữ kết nối SQLite an toàn đa luồng trong Tauri State
}

fn now_secs() -> i64 {
    // [M] Lấy Unix timestamp tính bằng giây
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

// [M] Mở file notes.db và tự tạo bảng `notes` nếu chưa tồn tại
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

// [M] Truy vấn danh sách ghi chú từ SQLite, lọc theo từ khóa tiêu đề, nội dung hoặc tag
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
    id: Option<i64>, // [M] None = INSERT bản ghi mới, Some(id) = UPDATE bản ghi đã có
    title: String,
    content: String,
    tag: String, // [M] Nhận nhãn phân loại từ WebView
    state: State<'_, AppState>,
) -> Result<Note, String> {
    let clean_title = if title.trim().is_empty() {
        "Ghi chu khong tieu de".to_string()
    } else {
        title.trim().to_string()
    };
    let clean_tag = tag.trim().to_string(); // [M]
    let ts_sec = now_secs();

    let conn = state
        .db
        .lock()
        .map_err(|_| "Loi khoa Mutex DB".to_string())?; // [M]

    let saved = if let Some(target_id) = id {
        let affected = conn // [M] Cập nhật trực tiếp bản ghi trong SQLite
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
        conn // [M] Chèn bản ghi mới vào bảng `notes`
            .execute(
                "INSERT INTO notes (title, content, tag, updated_at) VALUES (?1, ?2, ?3, ?4)",
                params![clean_title, content, clean_tag, ts_sec],
            )
            .map_err(|e| format!("Loi INSERT SQLite: {e}"))?;
        let new_id = conn.last_insert_rowid(); // [M] Lấy ID tự tăng vừa sinh ra trong SQLite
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
    // [M]
    let conn = state
        .db
        .lock()
        .map_err(|_| "Loi khoa Mutex DB".to_string())?; // [M]
    let affected = conn // [M] Xóa bản ghi khỏi SQLite
        .execute("DELETE FROM notes WHERE id = ?1", params![id])
        .map_err(|e| format!("Loi DELETE SQLite: {e}"))?;
    if affected == 0 {
        return Err(format!("Khong tim thay ghi chu ID {id}"));
    }
    Ok(())
}

fn main() {
    let conn = init_database(DB_FILE).expect("Khong the khoi tao co so du lieu SQLite"); // [M]

    let app_state = AppState {
        db: Mutex::new(conn), // [M]
    };

    tauri::Builder::default()
        .manage(app_state)
        .invoke_handler(tauri::generate_handler![get_notes, save_note, delete_note])
        .run(tauri::generate_context!())
        .expect("Loi nghiem trong khi chay ung dung Tauri");
}

// 4. Chạy và kiểm tra
// cargo run
// Tạo 2–3 ghi chú kèm #tag khác nhau (ví dụ rust, work), lưu lại rồi gõ từ khóa vào ô Tim tieu de, noi dung, tag... ở thanh bên trái để kiểm tra lọc SQLite trực tiếp và kiểm tra file notes.db vừa sinh ra trong thư mục dự án.

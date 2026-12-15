#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")] // Ẩn cửa sổ console đen khi build bản release trên Windows

use serde::{Deserialize, Serialize}; // Chuyển đổi qua lại giữa struct Rust và JSON gửi xuống WebView / lưu ra file
use std::fs; // Đọc và ghi file notes.json trên ổ đĩa cục bộ
use std::path::PathBuf; // Quản lý đường dẫn file lưu trữ an toàn
use std::sync::Mutex; // Bảo vệ dữ liệu dùng chung giữa nhiều lệnh gọi bất đồng bộ từ giao diện
use std::time::{SystemTime, UNIX_EPOCH}; // Lấy mốc thời gian hiện tại (giây/mili-giây) cho ghi chú
use tauri::State; // Truy cập trạng thái dùng chung (AppState) bên trong các hàm #[tauri::command]

const NOTES_FILE: &str = "notes.json"; // Tên file lưu toàn bộ ghi chú tại thư mục chạy ứng dụng

#[derive(Serialize, Deserialize, Clone)] // Cho phép chuyển struct Note sang JSON và sao chép trong bộ nhớ
struct Note {
    id: u64,         // Mã định danh duy nhất của ghi chú (dùng timestamp mili-giây)
    title: String,   // Tiêu đề ghi chú
    content: String, // Nội dung chi tiết của ghi chú
    updated_at: u64, // Thời điểm cập nhật gần nhất (Unix timestamp giây)
}

struct AppState {
    notes: Mutex<Vec<Note>>, // Danh sách ghi chú trên RAM được khóa an toàn bằng Mutex
    storage_path: PathBuf,   // Đường dẫn tới file notes.json trên ổ đĩa
}

// Hàm tiện ích lấy thời gian hiện tại tính bằng mili-giây để làm ID duy nhất
fn now_millis() -> u64 {
    SystemTime::now() // Lấy giờ hệ thống hiện tại
        .duration_since(UNIX_EPOCH) // Tính khoảng thời gian từ 01/01/1970
        .unwrap_or_default() // Trả về 0 nếu đồng hồ hệ thống bị lệch ngược
        .as_millis() as u64 // Đổi sang mili-giây kiểu u64
}

// Đọc danh sách ghi chú từ file notes.json khi khởi động app
fn load_notes_from_disk(path: &PathBuf) -> Vec<Note> {
    fs::read_to_string(path) // Đọc toàn bộ nội dung file JSON thành chuỗi String
        .ok() // Bỏ qua lỗi nếu file chưa tồn tại ở lần chạy đầu tiên
        .and_then(|raw| serde_json::from_str::<Vec<Note>>(&raw).ok()) // Giải mã JSON thành Vec<Note>
        .unwrap_or_default() // Trả về danh sách rỗng nếu chưa có file hoặc JSON lỗi
}

// Ghi toàn bộ danh sách ghi chú từ RAM xuống file notes.json
fn save_notes_to_disk(path: &PathBuf, notes: &[Note]) -> Result<(), String> {
    let json = serde_json::to_string_pretty(notes) // Chuyển Vec<Note> sang chuỗi JSON định dạng đẹp
        .map_err(|e| format!("Loi dinh dang JSON: {e}"))?; // Đổi lỗi serde sang String trả về Frontend
    fs::write(path, json) // Ghi đè nội dung JSON xuống ổ đĩa
        .map_err(|e| format!("Loi ghi file {}: {e}", path.display())) // Báo lỗi chi tiết nếu ghi thất bại
}

// Lệnh Tauri 1: Frontend gọi `invoke('get_notes')` để lấy toàn bộ ghi chú hiện có
#[tauri::command]
fn get_notes(state: State<'_, AppState>) -> Result<Vec<Note>, String> {
    let notes = state
        .notes
        .lock()
        .map_err(|_| "Loi khoa Mutex".to_string())?; // Khóa Mutex để đọc danh sách
    Ok(notes.clone()) // Trả bản sao danh sách ghi chú về cho JavaScript hiển thị
}

// Lệnh Tauri 2: Frontend gọi `invoke('save_note', { id, title, content })` để tạo mới hoặc cập nhật ghi chú
#[tauri::command]
fn save_note(
    id: Option<u64>,            // None nếu tạo mới, Some(id) nếu đang sửa ghi chú đã có
    title: String,              // Tiêu đề nhận từ ô input trên WebView
    content: String,            // Nội dung nhận từ khung soạn thảo trên WebView
    state: State<'_, AppState>, // Truy cập trạng thái ứng dụng được Tauri quản lý
) -> Result<Note, String> {
    let clean_title = if title.trim().is_empty() {
        // Kiểm tra nếu người dùng để trống tiêu đề
        "Ghi chu khong tieu de".to_string() // Đặt tiêu đề mặc định
    } else {
        title.trim().to_string() // Cắt khoảng trắng thừa hai đầu tiêu đề
    };

    let mut notes = state
        .notes
        .lock()
        .map_err(|_| "Loi khoa Mutex".to_string())?; // Khóa Mutex để chỉnh sửa
    let ts_ms = now_millis(); // Lấy mốc thời gian mili-giây hiện tại
    let ts_sec = ts_ms / 1000; // Đổi sang giây để lưu mốc cập nhật

    let saved = if let Some(target_id) = id {
        // Trường hợp cập nhật ghi chú cũ theo `target_id`
        if let Some(existing) = notes.iter_mut().find(|n| n.id == target_id) {
            // Tìm ghi chú khớp ID
            existing.title = clean_title; // Cập nhật tiêu đề mới
            existing.content = content; // Cập nhật nội dung mới
            existing.updated_at = ts_sec; // Cập nhật thời gian sửa
            existing.clone() // Nhân bản ghi chú đã sửa để trả về Frontend
        } else {
            return Err(format!("Khong tim thay ghi chu ID {target_id}")); // Báo lỗi nếu ID không tồn tại
        }
    } else {
        // Trường hợp tạo ghi chú mới hoàn toàn
        let new_note = Note {
            id: ts_ms,          // Dùng timestamp mili-giây làm ID duy nhất
            title: clean_title, // Gán tiêu đề
            content,            // Gán nội dung
            updated_at: ts_sec, // Gán thời gian tạo
        };
        notes.insert(0, new_note.clone()); // Đưa ghi chú mới nhất lên đầu danh sách
        new_note // Trả về ghi chú vừa tạo
    };

    save_notes_to_disk(&state.storage_path, &notes)?; // Lưu ngay danh sách mới xuống file notes.json
    Ok(saved) // Trả bản ghi đã lưu thành công về JavaScript
}

// Lệnh Tauri 3: Frontend gọi `invoke('delete_note', { id })` để xóa 1 ghi chú theo ID
#[tauri::command]
fn delete_note(id: u64, state: State<'_, AppState>) -> Result<(), String> {
    let mut notes = state
        .notes
        .lock()
        .map_err(|_| "Loi khoa Mutex".to_string())?; // Khóa Mutex
    let before = notes.len(); // Ghi nhận số lượng phần tử trước khi xóa
    notes.retain(|n| n.id != id); // Giữ lại mọi ghi chú có ID khác `id` cần xóa
    if notes.len() == before {
        // Nếu độ dài không đổi tức là không tìm thấy ID
        return Err(format!("Khong tim thay ghi chu ID {id}")); // Báo lỗi về Frontend
    }
    save_notes_to_disk(&state.storage_path, &notes)?; // Cập nhật lại file notes.json sau khi xóa
    Ok(()) // Báo xóa thành công
}

fn main() {
    let storage_path = PathBuf::from(NOTES_FILE); // Xác định đường dẫn file lưu trữ notes.json
    let initial_notes = load_notes_from_disk(&storage_path); // Nạp sẵn dữ liệu cũ từ đĩa vào RAM

    let app_state = AppState {
        notes: Mutex::new(initial_notes), // Đưa danh sách ghi chú vào Mutex an toàn đa luồng
        storage_path,                     // Lưu đường dẫn file vào state
    };

    tauri::Builder::default() // Khởi tạo trình dựng ứng dụng Tauri v2
        .manage(app_state) // Đăng ký AppState để mọi lệnh #[tauri::command] có thể truy cập
        .invoke_handler(tauri::generate_handler![get_notes, save_note, delete_note]) // Đăng ký các hàm Rust cho JS gọi
        .run(tauri::generate_context!()) // Nạp cấu hình từ tauri.conf.json và mở cửa sổ WebView2
        .expect("Loi nghiem trong khi chay ung dung Tauri"); // Dừng chương trình nếu khởi tạo WebView thất bại
}

// 8. Chạy và kiểm tra
// # Lần đầu biên dịch crate tauri mất khoảng 1-2 phút; các lần sau chỉ mất vài giây
// New-Item -ItemType Directory -Force icons | Out-Null
// [byte[]]$ico = @(
//   0x00,0x00,0x01,0x00,0x01,0x00,
//   0x01,0x01,0x00,0x00,0x01,0x00,0x20,0x00,0x30,0x00,0x00,0x00,0x16,0x00,0x00,0x00,
//   0x28,0x00,0x00,0x00,0x01,0x00,0x00,0x00,0x02,0x00,0x00,0x00,0x01,0x00,0x20,0x00,
//   0x00,0x00,0x00,0x00,0x08,0x00,0x00,0x00,0x00,0x00,0x00,0x00,0x00,0x00,0x00,0x00,
//   0x00,0x00,0x00,0x00,0x00,0x00,0x00,0x00,
//   0xEB,0x63,0x25,0xFF,0x00,0x00,0x00,0x00
// )
// [System.IO.File]::WriteAllBytes("$PWD\icons\icon.ico", $ico)

// cargo run

- Nhóm 8: Ứng dụng Desktop lai Web & Tự động hóa Trình duyệt (Tauri & Browser)
Dành cho các app cần giao diện phức tạp nhưng vẫn giữ lõi Rust siêu nhẹ.

tauri-note-app (tauri + HTML/JS): App Desktop thực thụ dùng WebView có sẵn của Windows (file cài chỉ ~3-5MB thay vì ~150MB của Electron), backend Rust xử lý đọc/ghi file và SQLite.

cdp-inspector (tokio-tungstenite + reqwest): Kết nối thẳng vào Chrome DevTools Protocol (WebSocket) từ Rust để điều khiển tab trình duyệt, chụp ảnh trang web và trích xuất DOM mà không cần Selenium/Playwright.

# ---
cargo new tauri-note-app
cd tauri-note-app
mkdir ui, capabilities

- 
cargo new cdp-inspector
cd cdp-inspector
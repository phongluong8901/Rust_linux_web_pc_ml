- - Nhóm 4: Full-stack Rust & SSR (Không cần viết JS/React)
Dùng Rust render thẳng HTML trên server (tốc độ phản hồi tính bằng micro-giây) hoặc viết giao diện Reactive tương tự React nhưng chạy bằng WebAssembly.

Gợi ý 6 — htmx-dashboard (axum + askama + HTMX): Xây dựng trang quản trị hệ thống (giám sát CPU/RAM, quản lý tác vụ, tìm kiếm live). Server Rust trả về các mảnh HTML đã compile sẵn thành mã máy bằng askama, không cần build Node.js/Webpack.

Gợi ý 7 — leptos-app (Leptos Full-stack): Ứng dụng web Full-stack dùng chung 1 codebase Rust cho cả Frontend và Backend. Tận dụng Server Functions để gọi thẳng hàm Backend từ nút bấm Frontend mà không cần tự viết REST API thủ công.

# --
Sang Nhóm 4 — Project 6: htmx-dashboard (axum + askama + HTMX).

Khác với cách làm web truyền thống (Backend trả JSON → Frontend viết React/JS để vẽ), mô hình này để Rust render thẳng HTML từ server:

askama: Biên dịch file .html thành code Rust ngay lúc build (kiểm tra lỗi biến ngay khi compile, tốc độ gần như ghi thẳng chuỗi).

HTMX: Chỉ cần thêm vài thuộc tính vào thẻ HTML (hx-post, hx-get...) để cập nhật từng phần trang web mà không cần viết dòng JavaScript nào.

# ---
cargo new htmx-dashboard
cd htmx-dashboard
mkdir templates

cargo new leptos-app
cd leptos-app
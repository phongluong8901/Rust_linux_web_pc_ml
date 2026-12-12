Chuẩn rồi, còn Project 7: leptos-app (Leptos) trong Nhóm 4.

Khác với htmx-dashboard (server trả HTML tĩnh từng mảnh), Leptos cho phép bạn viết giao diện Reactive giống hệt React (dùng Signals và macro view!) nhưng 100% bằng Rust, biên dịch ra WebAssembly.

Lộ trình 3 bước cho leptos-app:

Bước 1: Cài trunk (trình build/live-reload nhẹ cho Leptos) + viết component đầu tiên dùng signal và view! (bộ đếm tương tác không cần viết 1 dòng JS).

Bước 2: Xây dựng danh sách quản lý Node/Task reactive với <For>, lọc trạng thái và form nhập liệu hoàn toàn bằng Rust.

Bước 3: Nâng cấp sang Full-stack (axum + Server Functions) để gọi thẳng hàm Backend từ nút bấm Frontend.

# ---
Bước 1: Cài trunk và chạy Component Leptos đầu tiên
1. Cài trunk (chỉ cần làm 1 lần)
(Nếu mở cửa sổ PowerShell mới, nhớ chạy dòng $env:Path trước để tránh gọi nhầm MSYS2.)

PowerShell


$env:Path = "$env:USERPROFILE\.cargo\bin;$env:Path"
cargo install --locked trunk
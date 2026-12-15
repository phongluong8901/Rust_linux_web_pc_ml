Sang Nhóm 3 (RustPC — Ứng dụng Desktop GUI thuần Rust bằng eframe/egui) với Project 1: rust-md-pad — trình soạn thảo Markdown gọn nhẹ có khung xem trước trực tiếp (Live Preview).

Lộ trình 3 bước cho rust-md-pad:

Bước 1: Dựng cửa sổ Desktop GUI bằng eframe + egui, chia 2 cột song song (trái: soạn thảo Markdown, phải: xem trước tức thì) kèm thanh trạng thái đếm dòng/từ/ký tự.

Bước 2: Tích hợp hộp thoại chọn file chuẩn Windows (rfd) để Mở (Ctrl+O), Lưu (Ctrl+S), Tạo mới (Ctrl+N) và hiển thị dấu * khi có thay đổi chưa lưu.

Bước 3: Nâng cấp bộ render Markdown (danh sách, trích dẫn, khối code, gạch ngang), nút chuyển Dark / Light mode và hỗ trợ kéo-thả file .md thẳng vào cửa sổ.
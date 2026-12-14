Sang Project 2 (Nhóm 1 — RustPC): clipboard-vault (arboard + rusqlite) — công cụ chạy ngầm ghi lại lịch sử Ctrl+C vào SQLite, cho phép xem lại và nạp ngược vào clipboard.

Lộ trình 3 bước cho clipboard-vault:

Bước 1: Theo dõi clipboard định kỳ bằng arboard, lưu các đoạn văn bản mới vào SQLite (rusqlite kèm bundled để tự biên dịch SQLite, tránh thiếu DLL trên Windows), chống lưu trùng liên tiếp và hỗ trợ lệnh list / copy <id>.

Bước 2: Thêm tìm kiếm từ khóa, ghim mục quan trọng (pin), xóa mục cũ và giới hạn kích thước nội dung lưu.

Bước 3: Dựng giao diện TUI tìm kiếm & copy tức thì bằng ratatui + crossterm, chạy song song luồng watcher ngầm và màn hình lọc trực tiếp.


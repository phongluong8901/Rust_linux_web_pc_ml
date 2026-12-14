Sang Project 3 (project cuối của Nhóm 1 — RustPC): file-organizer (notify + walkdir) — công cụ tự động dọn dẹp và phân loại file trong thư mục (như Downloads) vào các thư mục con (Images/, Docs/, Archives/, Installers/, Media/, Code/).

Lộ trình 3 bước cho file-organizer:

Bước 1: Quét thư mục 1 lần bằng walkdir, phân loại file theo đuôi mở rộng, xử lý an toàn khi trùng tên (anh (1).png) và hỗ trợ cờ --dry-run (xem trước kết quả mà chưa di chuyển thật).

Bước 2: Chạy ngầm theo thời gian thực bằng notify — hễ có file mới thả vào là tự phân loại ngay, tự bỏ qua các file đang tải dở (.crdownload, .part, .tmp).

Bước 3: Đọc quy tắc phân loại từ file cấu hình ngoài (rules.json) + ghi lịch sử di chuyển và hỗ trợ lệnh undo để hoàn tác về vị trí cũ.

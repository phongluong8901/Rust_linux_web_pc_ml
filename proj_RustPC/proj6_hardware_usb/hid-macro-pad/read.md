Sang Project 3 (project cuối của Nhóm 6 — RustPC): hid-macro-pad (hidapi) — đọc trực tiếp gói tin thô (raw HID report) từ thiết bị USB HID (tay cầm chơi game, bàn phím phụ/macro pad, núm xoay USB, đầu thu thiết bị ngoại vi...) để ánh xạ thành phím tắt hoặc lệnh chạy trên PC.

Lộ trình 3 bước cho hid-macro-pad:

Bước 1: Liệt kê toàn bộ thiết bị USB HID đang cắm trên PC (list — kèm VID:PID, tên hãng, tên sản phẩm, Usage Page) và đọc luồng byte thô thời gian thực (dump <VID> <PID>).

Bước 2: Giải mã trạng thái nút bấm (so sánh byte thay đổi giữa 2 gói tin liên tiếp) và tích hợp enigo để ánh xạ nút bấm phần cứng thành tổ hợp phím tắt / macro trên Windows.

Bước 3: Nạp cấu hình macro từ file macros.json (serde_json) để tự do gán nút bấm mở ứng dụng, gõ đoạn text mẫu hoặc chạy lệnh hệ thống mà không cần biên dịch lại code.
Bắt đầu Project 1 của Tầng 4: OS-Level Macro & GUI Automator (sys-macro)
Ở Bước 1, ta dựng khung chạy ngầm siêu nhẹ trên Windows:

Bắt sự kiện bàn phím/chuột toàn cục qua rdev.

Đọc/ghi clipboard qua arboard.

Gửi thao tác chuột/phím giả lập qua enigo.

Tổ hợp phím kích hoạt kịch bản mẫu: bấm F8 sẽ đọc nội dung hiện tại trong clipboard, gõ/dán ra vị trí con trỏ hiện tại và di chuột nhẹ để xác nhận.

# ---
cargo add serde --features derive
cargo add serde_json
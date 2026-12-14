Sang Nhóm 2 (RustPC — Tự động hóa PC, Phím tắt & Màn hình) với Project 1: auto-macro (enigo + rdev).

Lộ trình 3 bước cho auto-macro:

Bước 1: Làm quen với enigo để điều khiển chuột (di chuyển, click) và bàn phím (gõ chữ, nhấn phím chức năng, tổ hợp phím) tự động.

Bước 2: Gắn rdev (Global Hook) để lắng nghe toàn hệ thống, ghi lại (record) thao tác chuột/phím kèm khoảng trễ thời gian (delay_ms) và lưu ra macro.json.

Bước 3: Phát lại (replay) kịch bản từ macro.json với tùy chọn số lần lặp (--repeat), tốc độ (--speed) và phím Esc dừng khẩn cấp.
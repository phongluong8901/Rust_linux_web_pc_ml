Sang Project 2 (Nhóm 5 — RustPC): cam-snap (nokhwa + image) — mở Webcam trực tiếp bằng Rust, chụp ảnh định kỳ, phát hiện chuyển động (so sánh sai khác pixel giữa 2 frame liên tiếp) và tự động lưu ảnh khi có người đi qua.

Lộ trình 3 bước cho cam-snap:

Bước 1: Liệt kê Webcam đang gắn trên PC (nokhwa::query), mở luồng camera bằng Windows Media Foundation (input-native) và chụp 1 tấm ảnh lưu ra snaps/snap_<ts>.jpg.

Bước 2: Chế độ giám sát chuyển động (watch): đọc liên tục từng khung hình, chuyển sang ảnh xám (grayscale) và so sánh sai khác pixel giữa 2 frame liên tiếp — vượt ngưỡng (--threshold) thì tự động chụp lưu ảnh kèm cooldown.

Bước 3: Vẽ khung đỏ bao quanh vùng có chuyển động (Motion Bounding Box) trực tiếp lên ảnh lưu + hỗ trợ chế độ chụp định kỳ (timelapse).
Sang Project 3 (project cuối của Nhóm 5 — RustPC): mini-audio-player (rodio + eframe) — trình phát nhạc MP3/FLAC/WAV/OGG siêu nhẹ thuần Rust.

Lộ trình 3 bước cho mini-audio-player:

Bước 1: Dựng cửa sổ Desktop GUI bằng eframe, tích hợp rodio để mở file nhạc (rfd), điều khiển Play / Pause / Stop và thanh trượt chỉnh âm lượng (Volume).

Bước 2: Thêm danh sách phát (Playlist) — chọn nhiều file hoặc kéo-thả thẳng vào cửa sổ, chuyển bài (Prev / Next) và tự động phát bài tiếp theo.

Bước 3: Thêm thanh tua nhạc (Seek Bar) hiển thị thời gian hiện tại / tổng thời lượng (try_seek) và chế độ lặp (Repeat).
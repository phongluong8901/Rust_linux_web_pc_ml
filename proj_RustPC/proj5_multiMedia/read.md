- Nhóm 5: Âm thanh, Webcam & Đa phương tiện (Multimedia I/O)
Tương tác trực tiếp với card âm thanh, micro và camera trên PC ở độ trễ cực thấp.

mic-meter (cpal + ratatui): Thu âm trực tiếp từ micro theo thời gian thực, tính biên độ âm thanh (dB) và vẽ sóng âm / thanh VU-meter sống động ngay trên Terminal.

cam-snap (nokhwa + image): Mở Webcam trực tiếp bằng Rust, chụp ảnh định kỳ, phát hiện chuyển động (so sánh sai khác pixel giữa 2 frame liên tiếp) và tự lưu ảnh khi có người đi qua.

mini-audio-player (rodio + eframe): Trình phát nhạc MP3/FLAC/WAV siêu nhẹ (~3MB RAM), có thanh tua, chỉnh âm lượng và danh sách phát.

# ---
cargo new mic-meter
cd mic-meter

- 
cargo new cam-snap
cd cam-snap

- 
cargo new mini-audio-player
cd mini-audio-player
- Nhóm 3: Ứng dụng Desktop GUI thuần Rust (Native, không Electron)
Xây giao diện đồ họa mượt 60fps bằng egui (eframe) — biên dịch ra đúng 1 file .exe vài MB, chạy cả Windows lẫn Linux.

rust-md-pad (eframe + egui): Trình ghi chú Markdown chia đôi màn hình (bên trái gõ, bên phải preview trực tiếp), mở/lưu file cực nhanh và đếm từ.

lan-drop (eframe + tokio + UDP/TCP): Ứng dụng gửi file nội bộ giống AirDrop trong mạng LAN — tự động phát hiện máy khác cùng Wi-Fi qua UDP Broadcast và kéo thả gửi file tốc độ cao.

# ---
cargo new rust-md-pad
cd rust-md-pad

- 
cargo new lan-drop
cd lan-drop
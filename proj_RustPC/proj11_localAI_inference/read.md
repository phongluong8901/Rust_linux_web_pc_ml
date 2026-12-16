- Nhóm 11: AI Cục bộ & Xử lý Thông minh trên PC (Local AI Inference)
Chạy trực tiếp các mô hình AI nhẹ bằng CPU/GPU trên máy, không cần gọi API ngoài.

onnx-vision-cam (ort + nokhwa + image): Nạp mô hình ONNX (như YOLO) chạy trực tiếp trên PC để nhận diện vật thể từ Webcam theo thời gian thực.

voice-to-command (cpal + whisper-rs): Thu âm giọng nói từ micro, chuyển thành văn bản offline bằng Whisper và tự động thực thi lệnh trên PC (mở app, gõ phím, chạy script).

semantic-file-search (ort + sqlite): Đọc các file .txt/.md trong máy, tạo vector embedding cục bộ và tìm kiếm tài liệu theo ngữ nghĩa (không cần khớp chính xác từ khóa).

# ---
cargo new onnx-vision-cam
cd onnx-vision-cam

- 
cargo new voice-to-command
cd voice-to-command

- 
cargo new semantic-file-search
cd semantic-file-search
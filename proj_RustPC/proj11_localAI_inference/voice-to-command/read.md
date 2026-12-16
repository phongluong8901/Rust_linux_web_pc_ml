Giờ sang Project 2 của Nhóm 11: voice-to-command (cpal + whisper-rs) — thu âm giọng nói từ micro, chuyển sang văn bản offline bằng Whisper và ánh xạ thành lệnh thực thi trên PC.
Lộ trình 3 bước cho voice-to-command:
Bước 1: Liệt kê thiết bị thu âm (Micro) trên Windows bằng cpal, thu âm thanh f32 mono và xuất chuẩn WAV 16kHz mono (recorded.wav) để sẵn sàng đưa vào Whisper.
Bước 2: Tích hợp whisper-rs nạp mô hình Whisper .bin chạy offline trên PC để nhận diện giọng nói từ recorded.wav (hoặc luồng micro) thành chuỗi văn bản.
Bước 3: Xây dựng bộ phân tích ý định (Command Router) khớp từ khóa lệnh (mở ứng dụng, mở trình duyệt/URL, gõ phím, chạy script PowerShell) kèm cơ chế xác nhận an toàn trước khi thực thi.
# ---
Cách 1 (Nhanh nhất): Cài LLVM (chứa libclang.dll) và CMake qua winget
Chạy PowerShell quyền Administrator để cài LLVM và CMake, sau đó mở lại PowerShell mới để hệ thống nhận PATH và LIBCLANG_PATH:
Cài LLVM và CMake:
winget install -e --id LLVM.LLVM
winget install -e --id Kitware.CMake
Xác nhận: Lệnh winget hoàn tất không báo lỗi; trong thư mục C:\Program Files\LLVM\bin có file libclang.dll.
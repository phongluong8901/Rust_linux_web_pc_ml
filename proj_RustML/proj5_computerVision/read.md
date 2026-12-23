- Nhóm 5: Thị giác Máy tính Nâng cao (Computer Vision)
Mở rộng từ nhận diện vật thể cơ bản sang theo dõi chuyển động, OCR và phân đoạn ảnh.
yolo-bytetrack-counter (ort + image): Kết hợp mô hình YOLOv8/RT-DETR với thuật toán theo dõi đa vật thể ByteTrack (Kalman Filter + Hungarian matching) để đếm người/xe qua vạch.
offline-ocr-engine (ort + imageproc): Pipeline OCR 2 bước hoàn toàn offline (Text Detection bằng DBNet + Text Recognition bằng CRNN/SVTR) trích xuất chữ từ ảnh chụp hóa đơn/màn hình.
clip-image-search (candle / ort): Dùng mô hình CLIP (Vision + Text Encoder) để tìm kiếm ảnh trong thư mục cục bộ bằng mô tả văn bản tự nhiên.

# ---
cargo new yolo-bytetrack-counter
cd yolo-bytetrack-counter

- 
cargo new offline-ocr-engine
cd offline-ocr-engine
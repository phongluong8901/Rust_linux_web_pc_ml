Bắt đầu Nhóm 5 (Thị giác Máy tính Nâng cao — Computer Vision) với Project 1: yolo-bytetrack-counter (ort + image) — kết hợp mô hình YOLOv8 (chạy qua ONNX Runtime) với thuật toán theo dõi đa vật thể ByteTrack để đếm người/xe đi qua vạch.

Trước khi đọc code, bạn chỉ cần nắm 3 mảnh ghép cốt lõi của pipeline nhận diện & theo dõi vật thể thời gian thực:

Tiền xử lý Letterbox (640 × 640, NCHW):
YOLOv8 nhận đầu vào cố định [1, 3, 640, 640] (kiểu f32, giá trị [0.0, 1.0]). Thay vì kéo méo ảnh gốc, ta thu phóng giữ đúng tỷ lệ khung hình rồi đệm viền màu xám 114 (letterbox) để không làm biến dạng hình dáng người/xe.
Hậu xử lý & NMS (Non-Maximum Suppression):
Đầu ra của YOLOv8 có dạng [1, 84, 8400] (gồm 4 tọa độ hộp cx, cy, w, h + 80 xác suất lớp COCO cho 8.400 ô lưới). Một vật thể thường bị nhiều ô lưới đoán trùng nhau $\rightarrow$ ta dùng IoU (Intersection over Union) kết hợp NMS để giữ lại đúng 1 khung có độ tự tin cao nhất.
ByteTrack (Bước 2):
Nhận danh sách khung hình từ YOLO ở từng frame, dùng Kalman Filter dự đoán vị trí vật thể ở frame kế tiếp và ghép cặp 2 tầng (High-score trước, Low-score sau) để giữ nguyên track_id ngay cả khi vật thể bị che khuất tạm thời, rồi kiểm tra cắt qua vạch để đếm.

Lộ trình 2 bước cho yolo-bytetrack-counter:

Bước 1: Xây dựng lõi Letterbox Preprocessing, ONNX Runtime Inference (ort), và Postprocessing + NMS thuần Rust (tự động chạy thật nếu có file yolov8n.onnx, hoặc chạy chế độ mô phỏng offline nếu chưa tải model để kiểm chứng pipeline ngay).
Bước 2: Tự cài đặt thuật toán ByteTrack (Kalman Filter + IoU Matching 2 tầng) và Line Crossing Counter (đếm người/xe qua vạch theo 2 chiều vào/ra).
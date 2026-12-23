Sang Project 2 của Nhóm 5 (Computer Vision): offline-ocr-engine (ort + imageproc) — xây dựng pipeline OCR 2 bước hoàn toàn offline (Text Detection bằng DBNet $\rightarrow$ Text Recognition bằng CRNN/SVTR), tương tự kiến trúc của PaddleOCR.

Trước khi đọc code, bạn chỉ cần nắm 3 ý cốt lõi của pipeline OCR 2 bước:

Giai đoạn 1 — Text Detection (DBNet):
Ảnh hóa đơn/màn hình được đưa vào mô hình DBNet (det.onnx). Thay vì trả về tọa độ box như YOLO, DBNet trả về một bản đồ xác suất (Probability Map) có cùng kích thước ảnh: pixel nào thuộc vùng chữ có giá trị gần 1.0, nền có giá trị gần 0.0.
Ta dùng imageproc để nhị phân hóa (Thresholding) bản đồ xác suất này, sau đó chạy Connected Components để gom các pixel chữ liền kề thành từng khung chữ (Text Bounding Box), rồi nới rộng khung (Unclip) ra vài pixel để không cắt mất nét chữ.
Sắp xếp thứ tự đọc (Reading Order):
Các khung chữ tìm được từ Connected Components có thể lộn xộn. Ta phải sắp xếp lại theo dòng từ trên xuống dưới (y), và trong cùng một dòng thì từ trái sang phải (x).
Giai đoạn 2 — Text Recognition (CRNN/SVTR + CTC Decoding ở Bước 2):
Cắt (crop) từng khung chữ từ ảnh gốc, đưa về chiều cao chuẩn (32px hoặc 48px), chạy qua mạng nhận diện ký tự (rec.onnx) và giải mã đầu ra bằng thuật toán CTC Greedy Decoder.

Lộ trình 2 bước cho offline-ocr-engine:

Bước 1: Dựng hoàn chỉnh Giai đoạn 1 (DBNet Text Detection): tiền xử lý chuẩn hóa ImageNet, nhị phân hóa + tìm vùng chữ bằng imageproc::region_labelling::connected_components, nới khung (unclip), sắp xếp thứ tự đọc và vẽ khung kiểm chứng ra ảnh detected_boxes.png.
Bước 2: Dựng Giai đoạn 2 (CRNN/SVTR Text Recognition): cắt từng vùng chữ, chuẩn hóa tensor [1, 3, 48, W], tự cài đặt CTC Greedy Decoder (loại bỏ blank & gộp ký tự lặp) và ghép thành văn bản hoàn chỉnh.
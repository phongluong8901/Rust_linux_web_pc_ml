Bước 2: Code hoàn chỉnh (src/main.rs)
Dự án này dựng trọn vẹn mô hình Dual-Encoder kiểu CLIP (Radford et al., 2021) trong 1 file duy nhất:

Image Encoder & Text Encoder: Hai nhánh mạng độc lập chiếu đặc trưng ảnh và văn bản (khác hẳn chiều đầu vào) về cùng một không gian vector chung embed_dim = 16, sau đó chuẩn hóa L2 lên mặt cầu đơn vị.

Symmetric InfoNCE / CLIP Loss: Tính ma trận Cosine Similarity cỡ [N, N] giữa mọi cặp Ảnh–Văn bản trong batch, rồi tính trung bình Cross-Entropy theo cả 2 chiều (Ảnh -> Văn bản và Văn bản -> Ảnh) để kéo đường chéo chính (cặp khớp) lên gần +1.0 và đẩy các ô ngoài đường chéo (cặp lệch) xuống thấp.

Kiểm chứng trực quan: In hẳn ma trận Cosine Similarity 6x6 ở Step 0 (lộn xộn) và Step 120 (đường chéo chính sáng rực sát +1.0, các ô còn lại âm/thấp).
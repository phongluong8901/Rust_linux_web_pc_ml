Bước 2: Code hoàn chỉnh (src/main.rs)
Dự án này dựng trọn vẹn kiến trúc Vision Transformer (ViT — Dosovitskiy et al., 2020) đúng chuẩn:

Patch Embedding (16x16): Dùng mẹo chuẩn công nghiệp — một lớp Conv2d với kernel_size = 16, stride = 16 để vừa cắt ảnh 64x64 thành 16 patch 16x16 không chồng lấn, vừa chiếu tuyến tính mỗi patch sang vector d_model trong 1 phép tính duy nhất.

[CLS] Token & Positional Embedding: Ghép thêm 1 token học được [CLS] vào đầu chuỗi (16 + 1 = 17 token) rồi cộng thêm pos_emb để mạng biết vị trí không gian của từng mảnh ảnh.

Transformer Encoder (Bidirectional): Khác với GPT (có Causal Mask), ViT dùng Self-Attention 2 chiều để mọi patch nhìn thấy toàn bộ các patch còn lại trên ảnh.

Phân loại qua [CLS]: Lấy duy nhất vector đầu ra tại vị trí 0 ([CLS]) đưa qua lớp Linear để phân loại 3 dạng ảnh 64x64 RGB.
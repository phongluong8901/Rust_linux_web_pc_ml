Bước 2: Code hoàn chỉnh (src/main.rs)
Dự án này ghép đầy đủ các mảnh của một mô hình Decoder-only Transformer (GPT) trong 1 file duy nhất:

CharTokenizer: Tự xây từ điển ký tự từ tập văn bản mã nguồn Rust nhúng sẵn (chạy ngay không cần tải dataset ngoài).

Token Embedding + Positional Embedding: Biến chuỗi ID ký tự thành vector biểu diễn kèm vị trí.

Transformer Block (Pre-LayerNorm): LayerNorm -> Causal Multi-Head Self-Attention -> Residual -> LayerNorm -> MLP (Linear -> GELU -> Linear) -> Residual.

Autoregressive Generation: In ra đoạn chữ mô hình tự sinh ở Step 0 (ngẫu nhiên loạn xạ), Step 60 (bắt đầu ra từ khóa), và Step 150 (sinh ra cú pháp Rust có nghĩa).
- Nhóm 7: Suy luận LLM Cục bộ & Lượng tử hóa (Local LLM & Quantization)
Chạy mô hình ngôn ngữ lớn trên máy cá nhân và hiểu rõ kiến trúc Transformer.
gguf-inspector-loader (thuần Rust + memmap2): Tự viết bộ đọc định dạng nhị phân GGUF (header, metadata, tensor quantized Q4_0/Q8_0) bằng memory-mapped file.
candle-llama-cli (candle-transformers): Dựng công cụ chat CLI chạy trực tiếp mô hình LLaMA/Qwen/Phi dạng GGUF, tự cài đặt KV-Cache và các chiến lược lấy mẫu (Temperature, Top-K, Top-P).
structured-json-decoder (candle / llama-cpp-2): Ép LLM cục bộ sinh đầu ra tuân thủ tuyệt đối JSON Schema bằng kỹ thuật Grammar-Constrained Decoding (che logit các token sai cú pháp).
Bắt đầu Nhóm 7 (Suy luận LLM Cục bộ & Lượng tử hóa — Local LLM & Quantization) với Project 1: gguf-inspector-loader (memmap2 + thuần Rust) — tự viết bộ đọc định dạng nhị phân GGUF (chính là định dạng chuẩn của llama.cpp, Ollama và Candle để chạy Qwen/LLaMA cục bộ) bằng memory-mapped file (mmap) zero-copy.

Trước khi đọc code, bạn chỉ cần nắm 3 ý cốt lõi của định dạng nhị phân GGUF v3:

Cấu trúc Header cực kỳ gọn gàng (24 bytes đầu file):
magic (4 bytes): Luôn là chuỗi ASCII "GGUF" ([0x47, 0x47, 0x55, 0x46]).
version (u32, little-endian): Thường là 2 hoặc 3.
tensor_count (u64): Tổng số tensor (weight matrices) trong file.
metadata_kv_count (u64): Số cặp (key, value) chứa siêu dữ liệu (tên kiến trúc llama/qwen2, số layer, context length, tokenizer...).
Đọc Zero-Copy bằng memmap2:
Một file model .gguf thường nặng 2 GB – 16 GB. Nếu dùng std::fs::read() để chép cả file vào RAM thì vừa chậm vừa tốn gấp đôi bộ nhớ.
Với memmap2::Mmap, hệ điều hành ánh xạ thẳng file trên ổ cứng vào không gian địa chỉ ảo — ta chỉ đọc vài KB đầu để parse Header/Metadata/Tensor Info trong chưa tới 1 ms, còn hàng GB trọng số chỉ nạp vào RAM khi thực sự truy cập.
Nền tảng lượng tử hóa Q8_0 và Q4_0 (giải mã ở Bước 2):
Q8_0: Chia tensor thành từng block 32 số. Mỗi block lưu 1 scale d (f16 = 2 bytes) + 32 giá trị lượng tử i8 (32 bytes) $\rightarrow$ tổng 34 bytes/block (nén ~3.7x so với f32). Công thức giải lượng tử: $w_i = d \times q_i$.
Q4_0: Chia tensor thành từng block 32 số. Mỗi block lưu 1 scale d (f16 = 2 bytes) + 16 bytes (mỗi byte nhét 2 số 4-bit không dấu $0..15$, trừ offset 8 để về $-8..7$) $\rightarrow$ tổng 18 bytes/block (nén ~7.1x so với f32).

Lộ trình 2 bước cho gguf-inspector-loader:

Bước 1: Tự viết bộ đọc nhị phân GGUF v3 (Header, Metadata KV đầy đủ các kiểu dữ liệu, và Tensor Info), chạy bằng memmap2 trên file GGUF thật (nếu bạn truyền đường dẫn) hoặc tự sinh 1 file sample_model.gguf chuẩn định dạng ngay tại chỗ để kiểm chứng tức thì.
Bước 2: Tự cài đặt hàm Dequantize (giải lượng tử) thuần Rust cho cả 2 định dạng phổ biến nhất là Q8_0 và Q4_0 (kèm hàm tự chuyển đổi f16 -> f32 chuẩn IEEE 754) để đọc thẳng trọng số thực từ vùng nhớ mmap.
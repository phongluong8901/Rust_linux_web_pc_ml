Sang Project 2 của Nhóm 7: candle-llama-cli (candle-core + candle-nn + candle-transformers) — dựng công cụ chat CLI chạy mô hình LLaMA/Qwen dạng GGUF, tự cài đặt KV-Cache và bộ lấy mẫu (Temperature, Top-K, Top-P).

Trước khi đọc code, bạn chỉ cần nắm 3 ý cốt lõi của suy luận LLM (Autoregressive Decoding):

KV-Cache (giảm độ phức tạp từ $O(N^2)$ xuống $O(N)$):
Khi sinh token thứ $t$, cơ chế Causal Attention cần nhân $Q_t$ với toàn bộ $K_{1..t}$ và $V_{1..t}$ của các token trước đó.
Thay vì tính lại $K, V$ của cả đoạn văn bản từ đầu ở mỗi bước, ta lưu trữ (cache) ma trận K và V đã tính vào bộ nhớ. Ở bước sinh token mới, chỉ cần tính $Q_t, K_t, V_t$ cho đúng 1 token mới, nối vào cuối cache (Tensor::cat) rồi tính Attention.
Kiến trúc chuẩn LLaMA / Qwen:
Dùng RMSNorm (nhanh hơn LayerNorm vì không cần trừ mean) và SwiGLU FFN (SiLU(gate(x)) * up(x) -> down(...)) thay cho ReLU truyền thống.
Bộ lấy mẫu (Logit Sampler — Temperature, Top-K, Top-P):
Temperature ($T$): Chia logits cho $T$ trước khi Softmax ($T \to 0$ = chọn tham lam/chắc chắn; $T > 1$ = sáng tạo/ngẫu nhiên hơn).
Top-K: Chỉ giữ lại $K$ token có xác suất cao nhất, cắt bỏ toàn bộ phần đuôi.
Top-P (Nucleus Sampling): Sắp xếp xác suất giảm dần và chỉ lấy nhóm token nhỏ nhất sao cho tổng xác suất tích lũy $\ge P$ (vd: 0.9), giúp loại bỏ các từ vô nghĩa mà vẫn giữ độ đa dạng tự nhiên.

Lộ trình 2 bước cho candle-llama-cli:

Bước 1: Tự cài đặt trọn bộ lõi KV-Cache + LLaMA Decoder Block (RMSNorm + Causal Attention + SwiGLU) và LogitSampler (Temperature + Top-K + Top-P) bằng candle-core, kiểm chứng độ lệch sai số = 0.000000 giữa chạy có KV-Cache và không có KV-Cache.
Bước 2: Tích hợp candle-transformers (quantized_llama) để nạp trực tiếp file .gguf thật (nếu có) và hoàn thiện Chat CLI xuất token theo thời gian thực (streaming) kèm đo tốc độ tokens/giây.
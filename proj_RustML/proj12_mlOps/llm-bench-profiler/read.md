Sang Project 3 (project cuối cùng của Nhóm 12 — Model Serving & Production): llm-bench-profiler (tokio + reqwest) — công cụ đo hiệu năng mô hình phục vụ (tương thích OpenAI-compatible SSE streaming endpoint như Ollama, vLLM, llama.cpp server), tự động tính TTFT (Time To First Token), TPOT (Time Per Output Token), throughput (tokens/s) và phân vị độ trễ p50 / p95 / p99.

Trước khi đọc code, bạn chỉ cần nắm 3 chỉ số cốt lõi khi benchmark LLM serving:

TTFT (Time To First Token): Thời gian từ lúc gửi request đến khi nhận chunk/token đầu tiên — phản ánh độ trễ Prefill, queue chờ và dynamic batching.
TPOT (Time Per Output Token): Thời gian trung bình giữa các token tiếp theo trong pha Decode:
$$\text{TPOT} = \frac{t_{\text{last}} - t_{\text{first}}}{N_{\text{tokens}} - 1}$$
(Đảo nghịch của nó là tốc độ sinh token thực tế của luồng streaming).
Phân vị p50 / p95 / p99 & Concurrency: Luôn đo dưới tải đồng thời (concurrency) vì trung bình (mean) dễ che giấu tail latency khi queue bị nghẽn.
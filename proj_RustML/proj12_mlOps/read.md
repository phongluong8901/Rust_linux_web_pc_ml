- Nhóm 12: Triển khai Mô hình & MLOps (Model Serving & Production)
Đưa mô hình AI từ máy cá nhân lên dịch vụ chịu tải cao.
dynamic-batch-server (axum + ort + tokio): API suy luận hỗ trợ Dynamic Batching — gom nhiều request đến gần nhau trong cửa sổ 10–20ms thành 1 tensor batch duy nhất để tăng gấp nhiều lần thông lượng.
grpc-inference-worker (tonic + ort): Dịch vụ suy luận qua gRPC (tương tự NVIDIA Triton thu nhỏ) hỗ trợ nạp nóng (hot-reload) nhiều phiên bản mô hình và định tuyến A/B Testing.
llm-bench-profiler (tokio + reqwest): Công cụ đo hiệu năng mô hình phục vụ: tự động tính TTFT (Time To First Token), TPOT (Time Per Output Token), throughput (tokens/s) và phân vị độ trễ p50/p95/p99.
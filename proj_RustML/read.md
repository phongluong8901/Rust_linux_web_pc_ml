Lộ trình nhánh Rust ML (Machine Learning & AI) gồm 12 nhóm (36 dự án) bao phủ từ đại số tuyến tính, tự viết Autograd, học máy cổ điển, xử lý dữ liệu tốc độ cao, Computer Vision, Local LLM, Vector DB/RAG, Audio, Reinforcement Learning cho tới GPU Compute (wgpu/CUDA) và Model Serving.

- Nhóm 1: Đại số Tuyến tính, Tensor & Autograd (Math & Core Engine)
Hiểu tận gốc cơ chế tính toán ma trận và lan truyền ngược thay vì chỉ gọi thư viện hộp đen.
micrograd-rs (thuần Rust): Tự viết động cơ đạo hàm tự động (Reverse-mode Autograd) xây dựng đồ thị tính toán động và huấn luyện mạng MLP giải bài toán phân loại phi tuyến.
matrix-simd-bench (ndarray / faer): Hiện thực thuật toán nhân ma trận (GEMM) tối ưu bộ nhớ đệm (tiling/blocking) và so sánh hiệu năng với ndarray và faer.
mini-tensor-engine (thuần Rust + rayon): Xây dựng cấu trúc Tensor đa chiều hỗ trợ Broadcasting, Stride, Reshape không copy dữ liệu và tính toán song song trên CPU.

- Nhóm 2: Học máy Cổ điển (Classical Machine Learning)
Các thuật toán nhẹ, chạy cực nhanh và dễ giải thích cho dữ liệu dạng bảng.
linfa-tabular-pipeline (linfa + ndarray): Xây dựng pipeline huấn luyện Hồi quy tuyến tính, Logistic Regression và SVM, kèm chuẩn hóa dữ liệu và đánh giá Cross-Validation.
gbdt-from-scratch (rayon): Tự cài đặt cây quyết định (Decision Tree) và Gradient Boosted Trees (mô phỏng XGBoost thu nhỏ) chạy đa luồng trên dữ liệu CSV lớn.
anomaly-kmeans-pca (linfa-clustering + linfa-reduction): Gom cụm bằng K-Means/DBSCAN và giảm chiều bằng PCA để phát hiện điểm bất thường (Anomaly Detection) trong dữ liệu cảm biến/log.

- Nhóm 3: Khung Học sâu Thuần Rust (Deep Learning Frameworks)
Huấn luyện và tinh chỉnh mạng nơ-ron sâu trực tiếp bằng hệ sinh thái Rust hiện đại.
burn-mnist-cnn (burn): Dùng framework Burn xây dựng mạng CNN nhận diện chữ viết tay MNIST, hỗ trợ chuyển đổi linh hoạt backend (NdArray CPU, WGPU, LibTorch) mà không đổi code.
candle-resnet-finetune (candle-core + candle-nn): Dùng Candle (Hugging Face) nạp trọng số safetensors và tinh chỉnh (fine-tune) mạng phân loại ảnh tùy chỉnh.
custom-optimizer-lab (burn / candle): Tự cài đặt các bộ tối ưu hóa hiện đại (AdamW, RMSProp, Cosine Annealing LR Scheduler) và vẽ biểu đồ hội tụ loss ra terminal/CSV.

- Nhóm 4: Xử lý Dữ liệu & Feature Engineering (Dataframes & ETL)
Tiền xử lý hàng triệu dòng dữ liệu trước khi đưa vào mô hình với tốc độ vượt trội Python/Pandas.
polars-etl-pipeline (polars): Đọc/lọc/gom nhóm hàng triệu dòng từ file Parquet/CSV bằng Lazy Evaluation của Polars, tạo đặc trưng (feature engineering) và xuất tập train/test.
arrow-zero-copy-loader (arrow + parquet): Xây dựng DataLoader đọc batch trực tiếp từ định dạng Apache Arrow/Parquet theo cơ chế Zero-Copy để nạp vào mô hình mà không tốn RAM.
streaming-feature-store (tokio + polars): Tính toán đặc trưng cửa sổ trượt (rolling mean, z-score) theo thời gian thực trên luồng dữ liệu đến liên tục.

- Nhóm 5: Thị giác Máy tính Nâng cao (Computer Vision)
Mở rộng từ nhận diện vật thể cơ bản sang theo dõi chuyển động, OCR và phân đoạn ảnh.
yolo-bytetrack-counter (ort + image): Kết hợp mô hình YOLOv8/RT-DETR với thuật toán theo dõi đa vật thể ByteTrack (Kalman Filter + Hungarian matching) để đếm người/xe qua vạch.
offline-ocr-engine (ort + imageproc): Pipeline OCR 2 bước hoàn toàn offline (Text Detection bằng DBNet + Text Recognition bằng CRNN/SVTR) trích xuất chữ từ ảnh chụp hóa đơn/màn hình.
clip-image-search (candle / ort): Dùng mô hình CLIP (Vision + Text Encoder) để tìm kiếm ảnh trong thư mục cục bộ bằng mô tả văn bản tự nhiên.

- Nhóm 6: Xử lý Ngôn ngữ Tự nhiên & Tokenizer (NLP & Tokenizers)
Tối ưu hóa bước tách từ và phân loại văn bản tốc độ cao.
bpe-tokenizer-from-scratch (thuần Rust): Tự cài đặt thuật toán Byte-Pair Encoding (BPE) huấn luyện bộ từ điển từ tập văn bản thô (nền tảng của GPT/LLaMA).
fast-ner-classifier (tokenizers + ort): Kết hợp crate tokenizers của Hugging Face với mô hình BERT/DeBERTa ONNX để trích xuất thực thể (NER) và phân loại cảm xúc hàng nghìn câu/giây.
bm25-hybrid-ranker (rayon): Xây dựng bộ chỉ mục đảo (Inverted Index) và chấm điểm BM25 thuần Rust để kết hợp với Vector Search thành hệ thống tìm kiếm lai.

- Nhóm 7: Suy luận LLM Cục bộ & Lượng tử hóa (Local LLM & Quantization)
Chạy mô hình ngôn ngữ lớn trên máy cá nhân và hiểu rõ kiến trúc Transformer.
gguf-inspector-loader (thuần Rust + memmap2): Tự viết bộ đọc định dạng nhị phân GGUF (header, metadata, tensor quantized Q4_0/Q8_0) bằng memory-mapped file.
candle-llama-cli (candle-transformers): Dựng công cụ chat CLI chạy trực tiếp mô hình LLaMA/Qwen/Phi dạng GGUF, tự cài đặt KV-Cache và các chiến lược lấy mẫu (Temperature, Top-K, Top-P).
structured-json-decoder (candle / llama-cpp-2): Ép LLM cục bộ sinh đầu ra tuân thủ tuyệt đối JSON Schema bằng kỹ thuật Grammar-Constrained Decoding (che logit các token sai cú pháp).

- Nhóm 8: Vector Database, RAG & AI Agents
Xây dựng hạ tầng trí nhớ và điều phối công cụ cho ứng dụng AI.
mini-hnsw-vectordb (rayon + serde): Tự cài đặt chỉ mục đồ thị HNSW (Hierarchical Navigable Small World) để tìm kiếm láng giềng gần nhất (ANN) trên hàng trăm nghìn vector trong vài mili-giây.
local-rag-engine (ort + rusqlite + candle): Ghép nối hoàn chỉnh pipeline RAG cục bộ: Chunking → Embedding → Hybrid Search (BM25 + Cosine) → Reranker → Sinh câu trả lời bằng LLM.
rust-agent-runtime (tokio + reqwest + serde_json): Xây dựng bộ điều phối AI Agent chạy vòng lặp ReAct (Think → Tool Call → Observe) với hệ thống plugin công cụ an toàn và bộ nhớ hội thoại SQLite.

- Nhóm 9: Âm thanh, Giọng nói & Tín hiệu (Audio & Speech AI)
Xử lý tín hiệu số (DSP) kết hợp mô hình AI cho âm thanh thời gian thực.
mel-spectrogram-dsp (rustfft + hound): Tự tính biến đổi Fourier ngắn hạn (STFT), bộ lọc Mel và xuất phổ Mel-Spectrogram chuẩn đầu vào cho các mô hình âm thanh.
silero-vad-streamer (cpal + ort): Chạy mô hình Silero VAD (Voice Activity Detection) theo thời gian thực trên luồng micro để tự động cắt đúng đoạn có giọng nói và bỏ qua khoảng lặng.
local-tts-synthesizer (ort + cpal): Nạp mô hình Text-to-Speech nhẹ dạng ONNX (như Piper/Kokoro) để chuyển văn bản thành giọng nói offline và phát trực tiếp ra loa.

- Nhóm 10: Học Tăng cường & Điều khiển (Reinforcement Learning)
Ứng dụng học tăng cường vào trò chơi, tối ưu hóa và điều khiển robot.
tabular-q-learning-grid (thuần Rust): Cài đặt môi trường GridWorld/FrozenLake và thuật toán Q-Learning / SARSA, trực quan hóa quá trình hội tụ chính sách ngay trên terminal.
ppo-cartpole-burn (burn): Tự cài đặt thuật toán PPO (Proximal Policy Optimization) với Actor-Critic network để giải bài toán cân bằng con lắc ngược (CartPole) không cần Python.
onnx-policy-controller (ort + tokio): Xây dựng vòng lặp điều khiển thời gian thực tần số cao (50–200 Hz) nạp policy đã huấn luyện (.onnx), nhận trạng thái cảm biến và xuất lệnh hành động với độ trễ cực thấp.

- Nhóm 11: Tăng tốc Phần cứng & GPU Compute (WGPU, SIMD & Edge)
Khai thác tối đa sức mạnh phần cứng từ GPU tích hợp đến thiết bị biên.
wgpu-matmul-shader (wgpu + WGSL): Viết Compute Shader bằng WGSL chạy phép nhân ma trận và hàm kích hoạt (ReLU/Softmax) trực tiếp trên GPU đa nền tảng (Vulkan/DX12/Metal).
simd-dot-product (wide / std::arch): Tối ưu hóa phép tính Cosine Similarity và nhân vô hướng vector bằng lệnh AVX2/NEON thủ công, đo tốc độ tăng thêm so với vòng lặp thường.
int8-quantizer-tool (thuần Rust): Công cụ lượng tử hóa trọng số mô hình từ f32 xuống i8 (Post-Training Quantization đối xứng/bất đối xứng) và đo sai số đầu ra.

- Nhóm 12: Triển khai Mô hình & MLOps (Model Serving & Production)
Đưa mô hình AI từ máy cá nhân lên dịch vụ chịu tải cao.
dynamic-batch-server (axum + ort + tokio): API suy luận hỗ trợ Dynamic Batching — gom nhiều request đến gần nhau trong cửa sổ 10–20ms thành 1 tensor batch duy nhất để tăng gấp nhiều lần thông lượng.
grpc-inference-worker (tonic + ort): Dịch vụ suy luận qua gRPC (tương tự NVIDIA Triton thu nhỏ) hỗ trợ nạp nóng (hot-reload) nhiều phiên bản mô hình và định tuyến A/B Testing.
llm-bench-profiler (tokio + reqwest): Công cụ đo hiệu năng mô hình phục vụ: tự động tính TTFT (Time To First Token), TPOT (Time Per Output Token), throughput (tokens/s) và phân vị độ trễ p50/p95/p99.
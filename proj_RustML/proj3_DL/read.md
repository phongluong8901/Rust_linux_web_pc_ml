- Nhóm 3: Khung Học sâu Thuần Rust (Deep Learning Frameworks)
Huấn luyện và tinh chỉnh mạng nơ-ron sâu trực tiếp bằng hệ sinh thái Rust hiện đại.
burn-mnist-cnn (burn): Dùng framework Burn xây dựng mạng CNN nhận diện chữ viết tay MNIST, hỗ trợ chuyển đổi linh hoạt backend (NdArray CPU, WGPU, LibTorch) mà không đổi code.
candle-resnet-finetune (candle-core + candle-nn): Dùng Candle (Hugging Face) nạp trọng số safetensors và tinh chỉnh (fine-tune) mạng phân loại ảnh tùy chỉnh.
custom-optimizer-lab (burn / candle): Tự cài đặt các bộ tối ưu hóa hiện đại (AdamW, RMSProp, Cosine Annealing LR Scheduler) và vẽ biểu đồ hội tụ loss ra terminal/CSV.

# ---
cargo new burn-mnist-cnn
cd burn-mnist-cnn

- 
cargo new candle-resnet-finetune
cd candle-resnet-finetune

- 
cargo new custom-optimizer-lab
cd custom-optimizer-lab
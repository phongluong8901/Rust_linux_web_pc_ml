Lộ trình nhánh Rust DL (Deep Learning) gồm 12 nhóm (36 dự án) đi chuyên sâu vào kiến trúc mạng nơ-ron, cơ chế huấn luyện, mô hình tạo sinh (Transformer, Diffusion, Multimodal), tối ưu bộ nhớ/GPU và biên dịch đồ thị tính toán — tách biệt hẳn với phần học máy cổ điển hay ETL ở nhánh ML.

- Nhóm 1: Lõi Tính toán Tensor & Đồ thị Đạo hàm (Autograd & Graph Engine)
Tự xây dựng nền móng của một framework Deep Learning (tương tự PyTorch/Micrograd mở rộng).
tape-autograd-engine (thuần Rust): Cài đặt đồ thị tính toán động (Dynamic Computation Graph) theo cơ chế Tape, hỗ trợ lan truyền ngược cho các phép toán ma trận (matmul, conv2d, softmax, layernorm).
mixed-precision-scaler (half + thuần Rust): Tự cài đặt huấn luyện độ chính xác hỗn hợp (FP16 / BF16) kèm Loss Scaling động để tránh hiện tượng tràn số dưới (underflow) ở gradient.
activation-checkpointing (thuần Rust): Hiện thực kỹ thuật Gradient Checkpointing — bỏ qua lưu activation trung gian ở lượt forward và tính lại ở lượt backward để tiết kiệm 60–70% VRAM.

- Nhóm 2: Kiến trúc CNN & Thị giác Sâu (Modern Vision Architectures)
Nắm vững các khối xây dựng kinh điển và hiện đại của mạng tích chập.
resnet-residual-block (burn / candle): Tự dựng kiến trúc ResNet với Skip Connection, BatchNorm và Global Average Pooling để hiểu cách giải quyết hiện tượng tiêu biến đạo hàm (vanishing gradient).
unet-image-segmentation (burn): Xây dựng mạng U-Net (Encoder–Decoder kèm skip connection đa tỉ lệ) cho bài toán phân đoạn ảnh y tế hoặc tách nền (background removal).
convnext-modern-cnn (candle): Hiện thực các cải tiến của CNN hiện đại (Depthwise Separable Conv, LayerNorm thay BatchNorm, GELU, Inverted Bottleneck).

- Nhóm 3: Mạng Chuỗi & Kiến trúc Không gian Trạng thái (RNN, LSTM & SSM/Mamba)
Xử lý dữ liệu tuần tự dài và tìm hiểu thế hệ kiến trúc cạnh tranh trực tiếp với Transformer.
lstm-gru-seq2seq (burn): Tự cài đặt các cổng (Forget, Input, Output Gate) của LSTM/GRU cho bài toán dự báo chuỗi thời gian hoặc dịch máy mini.
mini-mamba-ssm (candle): Hiện thực khối Selective State Space Model (S6 / Mamba) thuần Rust với độ phức tạp tuyến tính $O(N)$ theo độ dài chuỗi.
rwkv-linear-attention (candle): Xây dựng lớp Time-Mixing và Channel-Mixing của kiến trúc RWKV — huấn luyện song song như Transformer nhưng suy luận như RNN tốn $O(1)$ bộ nhớ.

- Nhóm 4: Kiến trúc Transformer từ Con số 0 (Transformer Internals)
Tự tay viết từng thành phần bên trong các mô hình ngôn ngữ lớn hiện đại.
multihead-rope-attention (candle / burn): Tự cài đặt Scaled Dot-Product Attention, Causal Mask, RoPE (Rotary Positional Embedding) và GQA (Grouped-Query Attention).
gpt-pretrain-mini (burn): Huấn luyện từ đầu một mô hình GPT mini (vài triệu tham số) trên tập văn bản thuần (như truyện/mã nguồn Rust) để quan sát quá trình sinh chữ từ ngẫu nhiên đến có nghĩa.
moe-sparse-router (candle): Hiện thực lớp Mixture of Experts (MoE) với mạng Gating Top-K, Load Balancing Loss và định tuyến token vào các chuyên gia con.

- Nhóm 5: Tinh chỉnh Hiệu quả & Căn chỉnh (Fine-tuning, LoRA & Alignment)
Tùy biến mô hình lớn trên phần cứng hạn chế mà không cần huấn luyện lại toàn bộ trọng số.
lora-adapter-trainer (candle): Tự viết lớp LoRA (Low-Rank Adaptation) đóng băng ma trận trọng số gốc $W$ và chỉ cập nhật 2 ma trận hạng thấp $A \times B$, sau đó gộp (merge) lại thành 1 file safetensors.
dpo-preference-trainer (burn / candle): Hiện thực hàm mất mát DPO (Direct Preference Optimization) để căn chỉnh mô hình theo cặp câu trả lời (chosen vs. rejected) mà không cần mạng Reward riêng.
knowledge-distillation-lab (burn): Cài đặt quá trình chưng cất tri thức (KL Divergence trên soft logits + Temperature) truyền năng lực từ mô hình Teacher lớn sang Student nhỏ.

- Nhóm 6: Mô hình Tạo sinh Ảnh & Khuếch tán (Diffusion, VAE & Flow Matching)
Hiểu cơ chế tạo ảnh từ nhiễu ngẫu nhiên của Stable Diffusion và Flux.
vae-latent-autoencoder (burn): Huấn luyện Variational Autoencoder (Encoder + Reparameterization Trick + KL Loss + Decoder) để nén ảnh xuống không gian ẩn (Latent Space).
ddpm-noise-scheduler (candle): Cài đặt lịch trình thêm/khử nhiễu DDPM / DDIM và huấn luyện mô hình khuếch tán sinh ảnh đơn giản từ nhiễu Gaussian.
flow-matching-sampler (candle): Hiện thực thuật toán Rectified Flow / Flow Matching (nền tảng của SD3 và Flux) dùng bộ giải ODE (Euler/Midpoint) để giảm số bước sinh ảnh.

- Nhóm 7: Học Đa phương thức (Multimodal Deep Learning)
Kết hợp đồng thời hình ảnh, văn bản và âm thanh trong cùng một không gian biểu diễn.
vit-patch-encoder (candle): Tự viết Vision Transformer (ViT) cắt ảnh thành các patch $16 \times 16$, chiếu tuyến tính, gắn Positional Embedding và phân loại qua [CLS] token.
contrastive-clip-loss (burn): Hiện thực hàm mất mát đối xứng InfoNCE / Contrastive Loss để kéo vector ảnh và văn bản khớp nhau lại gần trong không gian chung.
vlm-projector-bridge (candle): Dựng cầu nối MLP/Cross-Attention (kiểu LLaVA) chiếu đặc trưng từ Vision Encoder vào không gian embedding của LLM để hỏi đáp trực tiếp trên ảnh.

- Nhóm 8: Mạng Nơ-ron Đồ thị & Hình học 3D (GNN & 3D Deep Learning)
Áp dụng Deep Learning cho dữ liệu phi cấu trúc dạng mạng lưới và đám mây điểm.
gcn-message-passing (ndarray / burn): Cài đặt lớp Graph Convolutional Network (GCN) và GAT (Graph Attention) theo cơ chế truyền tin (Message Passing) trên ma trận kề thưa.
pointnet-3d-classifier (burn): Xây dựng mạng PointNet xử lý trực tiếp đám mây điểm 3D (LiDAR/Depth Camera) bất biến theo hoán vị bằng Max Pooling đối xứng.
mini-nerf-renderer (candle / wgpu): Hiện thực mạng MLP NeRF tối giản (Positional Encoding + Volume Rendering) tái tạo góc nhìn 3D từ tập ảnh 2D.

- Nhóm 9: Học Tăng cường Sâu (Deep Reinforcement Learning)
Kết hợp mạng nơ-ron sâu với bài toán ra quyết định và điều khiển liên tục.
dqn-replay-buffer (burn): Cài đặt Deep Q-Network với Experience Replay Buffer, Target Network cập nhật mềm (Soft Update) và chiến lược khám phá $\epsilon$-greedy.
sac-continuous-control (burn): Hiện thực thuật toán Soft Actor-Critic (SAC) (tối đa hóa Entropy + Twin Q-Networks) cho bài toán điều khiển hành động liên tục.
imitation-bc-policy (burn): Huấn luyện mạng chính sách bằng Behavioral Cloning từ tập quỹ đạo mẫu (trajectory dataset) và xuất ra định dạng ONNX.

- Nhóm 10: Lượng tử hóa & Nén Mô hình Sâu (Quantization & Pruning)
Thu nhỏ kích thước mô hình gấp 4–8 lần mà vẫn giữ độ chính xác để chạy mượt trên PC/Edge.
qat-fake-quantizer (burn): Cài đặt Quantization-Aware Training (QAT) dùng bộ ước lượng Straight-Through Estimator (STE) để mô hình tự thích nghi với sai số INT8 ngay lúc học.
awq-gptq-calibrator (candle / ndarray): Hiện thực thuật toán lượng tử hóa 4-bit nhận biết kích hoạt (mô phỏng AWQ/GPTQ) dựa trên tập dữ liệu hiệu chuẩn nhỏ.
magnitude-pruning-sparse (thuần Rust): Tỉa thưa trọng số có độ lớn nhỏ (Unstructured & Structured Channel Pruning) và lưu trữ dưới dạng ma trận thưa CSR để tăng tốc suy luận.

- Nhóm 11: Kernel GPU & Biên dịch Đồ thị DL (Custom Kernels & Compilers)
Đi xuống tầng thấp nhất của Deep Learning để tối ưu tốc độ tính toán trên phần cứng.
flash-attention-tiling (wgpu / cudarc): Hiện thực thuật toán FlashAttention (chia khối Q, K, V theo tile và tính Online Softmax) để không phải lưu ma trận attention $N \times N$ ra bộ nhớ toàn cục.
cubecl-custom-kernel (cubecl): Dùng CubeCL (ngôn ngữ viết GPU kernel bằng Rust của hệ sinh thái Burn) để viết kernel Fused Softmax / RMSNorm chạy đa nền tảng (CUDA, Vulkan, WGPU).
onnx-graph-optimizer (prost + ort): Tự đọc đồ thị protobuf .onnx, thực hiện tối ưu hóa cấp đồ thị như Operator Fusion (Conv + BatchNorm → Conv, MatMul + Add → Gemm) và gập hằng số (Constant Folding).

- Nhóm 12: Huấn luyện Phân tán & Quy mô Lớn (Distributed Training)
Mở rộng quá trình huấn luyện vượt qua giới hạn của một GPU hoặc một máy đơn lẻ.
ddp-ring-allreduce (tokio + ndarray): Mô phỏng thuật toán Ring-AllReduce qua TCP để đồng bộ gradient giữa nhiều worker mà không cần Parameter Server tập trung.
tensor-parallel-linear (tokio + candle): Cài đặt lớp Column/Row Parallel Linear (kiểu Megatron-LM) chia nhỏ một ma trận trọng số khổng lồ ra nhiều tiến trình/thiết bị để tính song song.
zero-optimizer-sharding (tokio): Mô phỏng ZeRO Stage 1 — phân mảnh trạng thái của bộ tối ưu Adam (momentum & variance) trên các node để giảm mạnh mức tiêu thụ RAM khi huấn luyện mô hình lớn.
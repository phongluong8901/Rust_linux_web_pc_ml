- Nhóm 1: Lõi Tính toán Tensor & Đồ thị Đạo hàm (Autograd & Graph Engine)
Tự xây dựng nền móng của một framework Deep Learning (tương tự PyTorch/Micrograd mở rộng).
tape-autograd-engine (thuần Rust): Cài đặt đồ thị tính toán động (Dynamic Computation Graph) theo cơ chế Tape, hỗ trợ lan truyền ngược cho các phép toán ma trận (matmul, conv2d, softmax, layernorm).
mixed-precision-scaler (half + thuần Rust): Tự cài đặt huấn luyện độ chính xác hỗn hợp (FP16 / BF16) kèm Loss Scaling động để tránh hiện tượng tràn số dưới (underflow) ở gradient.
activation-checkpointing (thuần Rust): Hiện thực kỹ thuật Gradient Checkpointing — bỏ qua lưu activation trung gian ở lượt forward và tính lại ở lượt backward để tiết kiệm 60–70% VRAM.
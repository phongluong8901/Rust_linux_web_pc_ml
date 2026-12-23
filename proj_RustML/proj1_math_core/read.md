- Nhóm 1: Đại số Tuyến tính, Tensor & Autograd (Math & Core Engine)
Hiểu tận gốc cơ chế tính toán ma trận và lan truyền ngược thay vì chỉ gọi thư viện hộp đen.
micrograd-rs (thuần Rust): Tự viết động cơ đạo hàm tự động (Reverse-mode Autograd) xây dựng đồ thị tính toán động và huấn luyện mạng MLP giải bài toán phân loại phi tuyến.
matrix-simd-bench (ndarray / faer): Hiện thực thuật toán nhân ma trận (GEMM) tối ưu bộ nhớ đệm (tiling/blocking) và so sánh hiệu năng với ndarray và faer.
mini-tensor-engine (thuần Rust + rayon): Xây dựng cấu trúc Tensor đa chiều hỗ trợ Broadcasting, Stride, Reshape không copy dữ liệu và tính toán song song trên CPU.

# ---
cargo new micrograd-rs
cd micrograd-rs

- 
cargo new matrix-simd-bench
cd matrix-simd-bench
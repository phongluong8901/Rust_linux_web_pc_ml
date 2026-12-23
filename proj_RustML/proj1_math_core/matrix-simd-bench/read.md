ang Project 2 của Nhóm 1 (Rust ML): matrix-simd-bench (ndarray + faer) — tự cài đặt thuật toán nhân ma trận (GEMM — General Matrix Multiply) tối ưu bộ nhớ đệm (CPU Cache) và đo tốc độ (GFLOPS) so với các thư viện chuẩn công nghiệp.

Trước khi đọc code, bạn chỉ cần nắm 3 ý cốt lõi về CPU Cache (lý do cùng một phép nhân ma trận mà cách viết này nhanh hơn cách viết kia 5–10 lần):

Ma trận trong RAM được lưu phẳng theo từng hàng (Row-Major):
Phần tử A[i][j] nằm ngay cạnh A[i][j+1] trong RAM. Khi CPU đọc A[i][j], nó tự động kéo sẵn cả một Cache Line (64 byte = 16 số f32) vào bộ nhớ đệm L1 siêu nhanh.
Tại sao vòng lặp kinh điển i -> j -> k (Naive) lại cực chậm?
Ở vòng trong cùng k, ta truy cập B[k][j] — tức là nhảy cóc qua từng hàng của ma trận B (mỗi bước nhảy cách nhau N phần tử). Việc nhảy cóc này gây Cache Miss liên tục, CPU phải ngồi chờ RAM.
Hai kỹ thuật tối ưu kinh điển:
Đảo vòng lặp i -> k -> j: Đưa j vào trong cùng để cả C[i][j] và B[k][j] đều chạy liên tiếp theo hàng (tận dụng tối đa Cache Line + trình biên dịch tự động vector hóa Auto-SIMD).
Chia khối (Cache Tiling / Blocking): Cắt ma trận lớn thành các khối vuông nhỏ (ví dụ 64 × 64) vừa khít bộ nhớ đệm L1/L2 Cache, tính xong hết trong khối rồi mới sang khối khác.

Lộ trình 2 bước cho matrix-simd-bench:

Bước 1: Tự cài đặt 3 phiên bản nhân ma trận thuần Rust (Naive i-j-k, Reordered i-k-j, và Cache-Tiled/Blocked), tự kiểm tra sai số và đo tốc độ ms + GFLOPS.
Bước 2: Tích hợp thêm ndarray và faer (thư viện đại số tuyến tính thuần Rust dùng SIMD AVX2/NEON) để đua tốc độ trực tiếp trên cùng một ma trận.
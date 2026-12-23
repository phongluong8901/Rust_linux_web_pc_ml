// Sang Bước 2 (bước cuối của matrix-simd-bench): tích hợp trực tiếp 2 thư viện đại số tuyến tính hàng đầu của Rust là ndarray và faer để đua tốc độ GFLOPS với 3 bản tự viết ở Bước 1 trên cùng một ma trận 512 × 512 (và có thể truyền kích thước bất kỳ qua tham số CLI, ví dụ cargo run --release -- 1024).

// Trước khi đọc code, bạn chỉ cần nắm 3 điểm khác biệt chính giữa 2 thư viện này:

// ndarray (mặc định, dùng matrixmultiply thuần Rust): Tương đương NumPy bên Python, API cực kỳ quen thuộc (a.dot(&b)). Bên dưới nó tự dùng micro-kernel tối ưu Cache và SIMD cơ bản.
// faer (thuần Rust hiện đại): Được viết chuyên sâu cho hiệu năng cao — tự động phát hiện tập lệnh CPU lúc chạy (AVX2 / FMA / AVX-512 trên x86_64 hoặc NEON trên ARM) và chia khối tối ưu cho cả L1/L2/L3 Cache, nên tốc độ thường tiệm cận hoặc ngang ngửa OpenBLAS/MKL.
// Kiểm tra chéo độ chính xác: Mọi bản tính (Naive, Reordered, Tiled, ndarray, faer) đều được so sai số tuyệt đối lớn nhất (max_abs_diff) với nhau để chắc chắn 100% không có lỗi tính toán.

use faer::Mat as FaerMat; // [M] Ma trận của thư viện faer
use ndarray::Array2; // [M] Ma trận 2 chiều của thư viện ndarray
use std::env;
use std::time::Instant;

// =========================================================================
// PHẦN 1: CẤU TRÚC MA TRẬN TỰ VIẾT (LƯU PHẲNG ROW-MAJOR)
// =========================================================================
struct Matrix {
    rows: usize,
    cols: usize,
    data: Vec<f32>,
}

impl Matrix {
    fn zeros(rows: usize, cols: usize) -> Self {
        Self {
            rows,
            cols,
            data: vec![0.0; rows * cols],
        }
    }

    // Sinh ma trận dữ liệu cố định (deterministic) trong khoảng [-0.5, 0.5]
    fn from_pattern(rows: usize, cols: usize, seed: f32) -> Self {
        let mut data = Vec::with_capacity(rows * cols);
        for i in 0..(rows * cols) {
            let val = ((i as f32 * 0.37 + seed).sin()) * 0.5;
            data.push(val);
        }
        Self { rows, cols, data }
    }
}

// =========================================================================
// PHẦN 2: 3 THUẬT TOÁN TỰ VIẾT TỪ BƯỚC 1 (NAIVE, REORDERED, CACHE-TILED)
// =========================================================================

// 1. Naive (i -> j -> k): nhảy cóc theo cột trên ma trận B -> Cache Miss liên tục
fn matmul_naive_ijk(a: &Matrix, b: &Matrix) -> Matrix {
    let (m, k_dim, n) = (a.rows, a.cols, b.cols);
    let mut c = Matrix::zeros(m, n);
    for i in 0..m {
        for j in 0..n {
            let mut sum = 0.0f32;
            for k in 0..k_dim {
                sum += a.data[i * k_dim + k] * b.data[k * n + j];
            }
            c.data[i * n + j] = sum;
        }
    }
    c
}

// 2. Reordered (i -> k -> j): duyệt liên tiếp theo hàng -> Cache Hit + LLVM Auto-SIMD
fn matmul_reordered_ikj(a: &Matrix, b: &Matrix) -> Matrix {
    let (m, k_dim, n) = (a.rows, a.cols, b.cols);
    let mut c = Matrix::zeros(m, n);
    for i in 0..m {
        let c_row = &mut c.data[i * n..(i + 1) * n];
        for k in 0..k_dim {
            let a_ik = a.data[i * k_dim + k];
            let b_row = &b.data[k * n..(k + 1) * n];
            for j in 0..n {
                c_row[j] += a_ik * b_row[j];
            }
        }
    }
    c
}

// 3. Cache-Tiled (block = 64): chia khối vuông nhỏ vừa khít L1/L2 Cache
fn matmul_tiled(a: &Matrix, b: &Matrix, block: usize) -> Matrix {
    let (m, k_dim, n) = (a.rows, a.cols, b.cols);
    let mut c = Matrix::zeros(m, n);
    for ii in (0..m).step_by(block) {
        let i_end = (ii + block).min(m);
        for kk in (0..k_dim).step_by(block) {
            let k_end = (kk + block).min(k_dim);
            for jj in (0..n).step_by(block) {
                let j_end = (jj + block).min(n);
                for i in ii..i_end {
                    let c_row = &mut c.data[i * n..i * n + j_end];
                    for k in kk..k_end {
                        let a_ik = a.data[i * k_dim + k];
                        let b_row = &b.data[k * n..k * n + j_end];
                        for j in jj..j_end {
                            c_row[j] += a_ik * b_row[j];
                        }
                    }
                }
            }
        }
    }
    c
}

// =========================================================================
// PHẦN 3: [M] HÀM ĐO THỜI GIAN TỔNG QUÁT (DÙNG CHO MỌI KIỂU TRẢ VỀ T)
// =========================================================================
fn bench<T, F>(name: &str, n: usize, f: F) -> T
where
    F: FnOnce() -> T,
{
    let start = Instant::now();
    let res = f();
    let secs = start.elapsed().as_secs_f64();

    // Phép nhân ma trận N x N tốn 2 * N^3 phép toán dấu phẩy động (FLOPs)
    let gflops = (2.0 * (n as f64).powi(3)) / (secs * 1e9);
    println!(
        "  {:<28} | {:>8.2} ms | {:>7.2} GFLOPS",
        name,
        secs * 1000.0,
        gflops
    );
    res
}

// So sánh sai số tuyệt đối lớn nhất giữa 2 mảng phẳng f32
fn max_diff_slice(a: &[f32], b: &[f32]) -> f32 {
    a.iter()
        .zip(b.iter())
        .map(|(x, y)| (x - y).abs())
        .fold(0.0f32, f32::max)
}

fn main() {
    // Cho phép truyền kích thước ma trận N từ dòng lệnh (mặc định 512)
    // Ví dụ: `cargo run --release -- 1024`
    let n: usize = env::args()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(512);

    // 1. Khởi tạo dữ liệu nguồn cho bản tự viết
    let a = Matrix::from_pattern(n, n, 1.0);
    let b = Matrix::from_pattern(n, n, 2.0);

    // 2. [M] Chuyển cùng dữ liệu đó sang `ndarray::Array2` (dùng chung mảng phẳng Row-Major)
    let nd_a = Array2::from_shape_vec((n, n), a.data.clone()).expect("Shape ndarray A hop le");
    let nd_b = Array2::from_shape_vec((n, n), b.data.clone()).expect("Shape ndarray B hop le");

    // 3. [M] Chuyển cùng dữ liệu đó sang `faer::Mat` bằng `from_fn(rows, cols, |i, j| ...)`
    // Lưu ý: `faer` tự quản lý bố cục bộ nhớ tối ưu (Column-Major + căn chỉnh SIMD alignment)
    let fa_a = FaerMat::<f32>::from_fn(n, n, |i, j| a.data[i * n + j]);
    let fa_b = FaerMat::<f32>::from_fn(n, n, |i, j| b.data[i * n + j]);

    println!("================ MATRIX-SIMD-BENCH (STEP 2) ================");
    println!(
        "Kich thuoc: {n} x {n} (f32) | Tong FLOPs: {:.2}M",
        2.0 * (n as f64).powi(3) / 1e6
    );
    println!("------------------------------------------------------------");

    // Chạy đua cả 5 phiên bản trên cùng 1 cặp ma trận
    let c_naive = bench("1. Custom Naive (i-j-k)", n, || matmul_naive_ijk(&a, &b));
    let c_ikj = bench("2. Custom Reordered (i-k-j)", n, || {
        matmul_reordered_ikj(&a, &b)
    });
    let c_tiled = bench("3. Custom Tiled (block=64)", n, || matmul_tiled(&a, &b, 64));

    // [M] Nhân ma trận bằng `ndarray`: gọi `.dot()`
    let c_nd = bench("4. ndarray (Array2::dot)", n, || nd_a.dot(&nd_b));

    // [M] Nhân ma trận bằng `faer`: toán tử `&fa_a * &fa_b` tự động chọn AVX2/FMA/NEON
    let c_faer = bench("5. faer (SIMD micro-kernel)", n, || &fa_a * &fa_b);

    // Chuyển kết quả `faer` về mảng phẳng Row-Major để kiểm tra sai số với `c_naive`
    let mut faer_flat = Vec::with_capacity(n * n);
    for i in 0..n {
        for j in 0..n {
            faer_flat.push(c_faer[(i, j)]);
        }
    }

    let nd_slice = c_nd.as_slice().expect("ndarray ket qua lien tuc");

    println!("------------------------------------------------------------");
    println!("Kiem tra sai so lon nhat (so voi ban goc Naive):");
    println!(
        "  - Reordered : {:.6e}",
        max_diff_slice(&c_naive.data, &c_ikj.data)
    );
    println!(
        "  - Tiled     : {:.6e}",
        max_diff_slice(&c_naive.data, &c_tiled.data)
    );
    println!(
        "  - ndarray   : {:.6e}",
        max_diff_slice(&c_naive.data, nd_slice)
    );
    println!(
        "  - faer      : {:.6e}",
        max_diff_slice(&c_naive.data, &faer_flat)
    );
    println!("============================================================");
}

// 3. Chạy và kiểm chứng trên PowerShell
// # 1. Chạy benchmark mặc định 512 x 512 ở chế độ --release
// cargo run --release

// # 2. Thử tăng lên 1024 x 1024 để thấy rõ sức mạnh của Cache Tiling, ndarray và faer
// cargo run --release -- 1024

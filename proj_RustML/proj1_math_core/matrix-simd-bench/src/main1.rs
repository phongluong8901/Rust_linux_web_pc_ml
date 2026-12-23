use std::time::Instant;

// =========================================================================
// PHẦN 1: CẤU TRÚC MA TRẬN LƯU PHẲNG (ROW-MAJOR)
// Lưu toàn bộ N x N phần tử trong 1 mảng phẳng Vec<f32> duy nhất thay vì Vec<Vec<f32>>
// Lý do: Vec<Vec<f32>> cấp phát mỗi hàng ở một vùng nhớ rời rạc -> rất tệ cho CPU Cache.
// Với mảng phẳng: phần tử ở hàng `row`, cột `col` nằm tại vị trí `row * cols + col`.
// =========================================================================
struct Matrix {
    rows: usize,
    cols: usize,
    data: Vec<f32>,
}

impl Matrix {
    // Tạo ma trận toàn số 0.0
    fn zeros(rows: usize, cols: usize) -> Self {
        Self {
            rows,
            cols,
            data: vec![0.0; rows * cols],
        }
    }

    // Tạo ma trận dữ liệu giả lập có quy luật (deterministic) để kết quả test luôn giống nhau
    fn from_pattern(rows: usize, cols: usize, seed: f32) -> Self {
        let mut data = Vec::with_capacity(rows * cols);
        for i in 0..(rows * cols) {
            // Tạo số thực nhỏ trong khoảng [-0.5, 0.5] tránh tràn số khi cộng dồn nhiều lần
            let val = (((i as f32 * 0.37 + seed).sin()) * 0.5) as f32;
            data.push(val);
        }
        Self { rows, cols, data }
    }
}

// =========================================================================
// PHẦN 2: PHIÊN BẢN 1 - NAIVE GEMM (VÒNG LẶP KINH ĐIỂN i -> j -> k)
// Công thức toán: C[i, j] = Tổng theo k của (A[i, k] * B[k, j])
// Nhược điểm: Khi `k` tăng từng 1 đơn vị, `B[k * n + j]` nhảy cóc cách nhau `n` phần tử
//             -> gây Cache Miss liên tục trên ma trận B!
// =========================================================================
fn matmul_naive_ijk(a: &Matrix, b: &Matrix) -> Matrix {
    assert_eq!(a.cols, b.rows, "So cot cua A phai bang so hang cua B");
    let m = a.rows;
    let k_dim = a.cols;
    let n = b.cols;
    let mut c = Matrix::zeros(m, n);

    for i in 0..m {
        for j in 0..n {
            let mut sum = 0.0f32;
            for k in 0..k_dim {
                // a.data[i * k_dim + k]: chạy liên tiếp theo hàng -> Cache HIT (tốt)
                // b.data[k * n + j]    : nhảy cóc theo cột        -> Cache MISS (rất chậm!)
                sum += a.data[i * k_dim + k] * b.data[k * n + j];
            }
            c.data[i * n + j] = sum;
        }
    }
    c
}

// =========================================================================
// PHẦN 3: PHIÊN BẢN 2 - LOOP REORDERING (ĐẢO THỨ TỰ VÒNG LẶP i -> k -> j)
// Bí quyết: Chỉ cần đảo `k` ra ngoài và đưa `j` vào trong cùng!
// - `a_ik` trở thành hằng số bất biến trong suốt vòng lặp `j` (giữ nguyên trong thanh ghi CPU).
// - Cả `c_row[j]` và `b_row[j]` đều tăng `j` liên tiếp +1 -> 100% Cache HIT.
// - Quan trọng hơn: khi biên dịch `--release`, trình biên dịch LLVM thấy 2 slice chạy liên tiếp
//   sẽ TỰ ĐỘNG chuyển vòng `for j` thành lệnh SIMD (AVX2 tính 8 số f32 cùng 1 nhịp xung)!
// =========================================================================
fn matmul_reordered_ikj(a: &Matrix, b: &Matrix) -> Matrix {
    assert_eq!(a.cols, b.rows);
    let m = a.rows;
    let k_dim = a.cols;
    let n = b.cols;
    let mut c = Matrix::zeros(m, n);

    for i in 0..m {
        // Cắt sẵn lát cắt (slice) của hàng `i` trong C để Rust bỏ kiểm tra biên (bounds check) bên trong
        let c_row = &mut c.data[i * n..(i + 1) * n];

        for k in 0..k_dim {
            let a_ik = a.data[i * k_dim + k];
            let b_row = &b.data[k * n..(k + 1) * n];

            // Vòng lặp siêu thân thiện với Cache & Auto-Vectorization (SIMD)
            for j in 0..n {
                c_row[j] += a_ik * b_row[j];
            }
        }
    }
    c
}

// =========================================================================
// PHẦN 4: PHIÊN BẢN 3 - CACHE TILING / BLOCKING (CHIA KHỐI VỪA L1/L2 CACHE)
// Khi ma trận rất lớn (ví dụ 1024x1024 = 4 MB), toàn bộ ma trận B không thể nằm gọn
// trong L1 Cache (thường chỉ 32 KB - 48 KB mỗi nhân CPU).
// Giải pháp: Cắt 3 chiều (i, k, j) thành các khối vuông nhỏ kích thước `BLOCK x BLOCK`
// (ví dụ 64x64 f32 = 16 KB -> vừa khít L1 Cache!), xử lý trọn vẹn từng khối nhỏ
// trước khi chuyển sang khối tiếp theo để tái sử dụng dữ liệu tối đa trong Cache.
// =========================================================================
fn matmul_tiled(a: &Matrix, b: &Matrix, block: usize) -> Matrix {
    assert_eq!(a.cols, b.rows);
    let m = a.rows;
    let k_dim = a.cols;
    let n = b.cols;
    let mut c = Matrix::zeros(m, n);

    // 3 vòng lặp ngoài nhảy theo từng khối `block` (ii, kk, jj)
    for ii in (0..m).step_by(block) {
        let i_end = (ii + block).min(m); // `.min(m)` xử lý an toàn khi kích thước không chia hết cho `block`

        for kk in (0..k_dim).step_by(block) {
            let k_end = (kk + block).min(k_dim);

            for jj in (0..n).step_by(block) {
                let j_end = (jj + block).min(n);

                // 3 vòng lặp trong chạy theo thứ tự i -> k -> j bên trong khối nhỏ vừa khít Cache
                for i in ii..i_end {
                    let c_row = &mut c.data[i * n..i * n + j_end];
                    for k in kk..k_end {
                        let a_ik = a.data[i * k_dim + k];
                        let b_row = &b.data[k * n..k * n + j_end];

                        // Chỉ duyệt trong phạm vi cột của khối hiện tại: jj..j_end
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
// PHẦN 5: HÀM KIỂM TRA SAI SỐ & ĐO HIỆU NĂNG (GFLOPS)
// - Phép nhân 2 ma trận N x N thực hiện N^3 phép nhân và N^3 phép cộng = 2 * N^3 phép toán dấu phẩy động (FLOPs).
// - GFLOPS = (2 * N^3) / (thời gian tính bằng giây * 10^9).
// =========================================================================
fn max_abs_diff(x: &Matrix, y: &Matrix) -> f32 {
    x.data
        .iter()
        .zip(y.data.iter())
        .map(|(a, b)| (a - b).abs())
        .fold(0.0f32, f32::max)
}

fn bench<F>(name: &str, n: usize, f: F) -> Matrix
where
    F: FnOnce() -> Matrix,
{
    let start = Instant::now();
    let res = f();
    let elapsed = start.elapsed();
    let secs = elapsed.as_secs_f64();

    // Tổng số phép tính dấu phẩy động (nhân + cộng) = 2 * N^3
    let flops = 2.0 * (n as f64).powi(3);
    let gflops = flops / (secs * 1e9);

    println!(
        "  {:<26} | {:>8.2} ms | {:>7.2} GFLOPS",
        name,
        secs * 1000.0,
        gflops
    );
    res
}

fn main() {
    // Kích thước ma trận vuông N x N (512x512 đủ lớn để thấy rõ sự khác biệt Cache & chạy nhanh)
    let n = 512;
    let a = Matrix::from_pattern(n, n, 1.0);
    let b = Matrix::from_pattern(n, n, 2.0);

    println!("================ MATRIX-SIMD-BENCH (STEP 1) ================");
    println!(
        "Kich thuoc ma tran: {n} x {n} (f32) | FLOPs: {:.2}M",
        2.0 * (n as f64).powi(3) / 1e6
    );
    println!("LUU Y: Luon chay bang `cargo run --release` de bat toi uu SIMD!");
    println!("------------------------------------------------------------");

    let c_naive = bench("1. Naive (i-j-k)", n, || matmul_naive_ijk(&a, &b));
    let c_ikj = bench("2. Reordered (i-k-j)", n, || matmul_reordered_ikj(&a, &b));
    let c_tiled = bench("3. Cache-Tiled (block=64)", n, || matmul_tiled(&a, &b, 64));

    // Kiểm tra độ chính xác: kết quả 3 thuật toán phải khớp nhau (sai số dấu phẩy động < 1e-4)
    let diff_ikj = max_abs_diff(&c_naive, &c_ikj);
    let diff_tiled = max_abs_diff(&c_naive, &c_tiled);

    println!("------------------------------------------------------------");
    println!("Kiem tra sai so (so voi Naive):");
    println!("  - Reordered max diff : {:.6e}", diff_ikj);
    println!("  - Tiled     max diff : {:.6e}", diff_tiled);
    println!("============================================================");
}

// 4. Chạy và kiểm chứng trên PowerShell (nhớ dùng --release)
// # BẮT BUỘC dùng --release để bật tối ưu hóa tốc độ & Auto-SIMD của LLVM
// cargo run --release

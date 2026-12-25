use std::time::Instant;

// ============================================================================
// DỰ ÁN 10.3: MAGNITUDE PRUNING (UNSTRUCTURED + STRUCTURED) & CSR (THUẦN RUST)
//
// Tại sao tỉa thưa (Pruning) lại giúp nén và tăng tốc mô hình?
//   - Mạng nơ-ron sâu thường dư thừa tham số rất lớn (Lottery Ticket Hypothesis).
//   - Có 2 hướng tỉa thưa chính:
//     1. Unstructured Pruning (Tỉa từng phần tử):
//        - Đặt w_ij = 0 nếu |w_ij| < threshold (ví dụ cắt 90% trọng số nhỏ nhất).
//        - Phải chuyển sang định dạng ma trận thưa CSR (Compressed Sparse Row)
//          gồm 3 mảng (values, col_indices, row_ptr) để thực sự tiết kiệm RAM
//          và bỏ qua phép nhân với số 0 khi suy luận (SpMV).
//     2. Structured Channel Pruning (Tỉa nguyên kênh/hàng):
//        - Tính độ quan trọng từng kênh đầu ra theo chuẩn L2: ||W[row, :]||_2.
//        - Xóa hẳn các hàng yếu nhất -> ma trận thu nhỏ kích thước vật lý
//          [out_dim, in_dim] -> [kept_dim, in_dim], chạy nhanh hơn ngay lập tức
//          trên mọi CPU/GPU mà không cần kernel thưa chuyên dụng!
// ============================================================================

/// Bộ sinh số giả ngẫu nhiên LCG (không cần crate ngoài)
struct FastRng {
    state: u64,
}

impl FastRng {
    fn new(seed: u64) -> Self {
        Self { state: seed }
    }
    fn next_u64(&mut self) -> u64 {
        self.state = self
            .state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.state
    }
    /// Số thực trong [-1.0, 1.0]
    fn next_signed(&mut self) -> f32 {
        let u = ((self.next_u64() >> 40) as f32) / ((1u64 << 24) as f32);
        u * 2.0 - 1.0
    }
}

/// Ma trận đặc (Dense Matrix) lưu theo hàng [rows, cols]
#[derive(Clone)]
struct DenseMatrix {
    rows: usize,
    cols: usize,
    data: Vec<f32>,
}

impl DenseMatrix {
    /// Tạo ma trận ngẫu nhiên mô phỏng trọng số mạng nơ-ron (phân phối tập trung quanh 0)
    fn random(rows: usize, cols: usize, rng: &mut FastRng) -> Self {
        let mut data = Vec::with_capacity(rows * cols);
        for _ in 0..(rows * cols) {
            // Lấy lập phương để tạo phân phối nhiều giá trị nhỏ gần 0 và ít giá trị lớn
            let u = rng.next_signed();
            data.push(u * u * u);
        }
        Self { rows, cols, data }
    }

    /// Phép nhân ma trận đặc với vector: y = W * x
    fn matvec(&self, x: &[f32]) -> Vec<f32> {
        assert_eq!(x.len(), self.cols);
        let mut y = vec![0.0f32; self.rows];
        for r in 0..self.rows {
            let row = &self.data[r * self.cols..(r + 1) * self.cols];
            let mut sum = 0.0f32;
            for c in 0..self.cols {
                sum += row[c] * x[c];
            }
            y[r] = sum;
        }
        y
    }

    /// Unstructured Magnitude Pruning: đưa `sparsity` (vd 0.90) trọng số nhỏ nhất về 0.0
    fn prune_unstructured(&mut self, sparsity: f32) -> f32 {
        let mut mags: Vec<f32> = self.data.iter().map(|v| v.abs()).collect();
        mags.sort_by(|a, b| a.partial_cmp(b).unwrap());

        let cutoff_idx = ((mags.len() as f32) * sparsity).min((mags.len() - 1) as f32) as usize;
        let threshold = mags[cutoff_idx];

        for v in &mut self.data {
            if v.abs() <= threshold {
                *v = 0.0;
            }
        }
        threshold
    }

    /// Structured Channel Pruning: giữ lại `(1 - prune_ratio)` kênh đầu ra có L2-norm lớn nhất
    /// Trả về ma trận đặc mới đã thu nhỏ kích thước vật lý + danh sách chỉ số kênh được giữ lại.
    fn prune_structured_channels(&self, prune_ratio: f32) -> (DenseMatrix, Vec<usize>) {
        // 1. Tính L2-norm cho từng kênh đầu ra (từng hàng)
        let mut norms: Vec<(usize, f32)> = (0..self.rows)
            .map(|r| {
                let row = &self.data[r * self.cols..(r + 1) * self.cols];
                let l2 = row.iter().map(|v| v * v).sum::<f32>().sqrt();
                (r, l2)
            })
            .collect();

        // 2. Sắp xếp giảm dần theo L2-norm để giữ lại các kênh mạnh nhất
        norms.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap());
        let keep_rows = ((self.rows as f32) * (1.0 - prune_ratio)).round().max(1.0) as usize;

        let mut kept_indices: Vec<usize> = norms.iter().take(keep_rows).map(|&(r, _)| r).collect();
        kept_indices.sort_unstable(); // Giữ nguyên thứ tự kênh gốc

        // 3. Đóng gói lại thành ma trận đặc kích thước [keep_rows, cols]
        let mut new_data = Vec::with_capacity(keep_rows * self.cols);
        for &r in &kept_indices {
            new_data.extend_from_slice(&self.data[r * self.cols..(r + 1) * self.cols]);
        }

        (
            DenseMatrix {
                rows: keep_rows,
                cols: self.cols,
                data: new_data,
            },
            kept_indices,
        )
    }

    fn memory_bytes(&self) -> usize {
        self.data.len() * std::mem::size_of::<f32>()
    }
}

// ============================================================================
// ĐỊNH DẠNG MA TRẬN THƯA CSR (COMPRESSED SPARSE ROW)
//   - `values`     : mảng chứa duy nhất các phần tử khác 0 (nnz phần tử)
//   - `col_indices`: chỉ số cột tương ứng của từng phần tử khác 0 (u32 -> 4 bytes)
//   - `row_ptr`    : mảng dài `rows + 1`, phần tử của hàng `r` nằm trong
//                    đoạn `row_ptr[r] .. row_ptr[r + 1]`
// ============================================================================
struct CsrMatrix {
    rows: usize,
    cols: usize,
    values: Vec<f32>,
    col_indices: Vec<u32>,
    row_ptr: Vec<usize>,
}

impl CsrMatrix {
    fn from_dense(dense: &DenseMatrix) -> Self {
        let mut values = Vec::new();
        let mut col_indices = Vec::new();
        let mut row_ptr = Vec::with_capacity(dense.rows + 1);
        row_ptr.push(0);

        for r in 0..dense.rows {
            let row = &dense.data[r * dense.cols..(r + 1) * dense.cols];
            for (c, &v) in row.iter().enumerate() {
                if v != 0.0 {
                    values.push(v);
                    col_indices.push(c as u32);
                }
            }
            row_ptr.push(values.len());
        }

        Self {
            rows: dense.rows,
            cols: dense.cols,
            values,
            col_indices,
            row_ptr,
        }
    }

    /// Sparse Matrix-Vector Multiplication (SpMV): chỉ tính trên phần tử khác 0!
    fn spmv(&self, x: &[f32]) -> Vec<f32> {
        assert_eq!(x.len(), self.cols);
        let mut y = vec![0.0f32; self.rows];

        for r in 0..self.rows {
            let start = self.row_ptr[r];
            let end = self.row_ptr[r + 1];
            let mut sum = 0.0f32;
            for idx in start..end {
                let col = self.col_indices[idx] as usize;
                sum += self.values[idx] * x[col];
            }
            y[r] = sum;
        }
        y
    }

    fn nnz(&self) -> usize {
        self.values.len()
    }

    fn memory_bytes(&self) -> usize {
        self.values.len() * std::mem::size_of::<f32>()
            + self.col_indices.len() * std::mem::size_of::<u32>()
            + self.row_ptr.len() * std::mem::size_of::<usize>()
    }
}

fn main() {
    let mut rng = FastRng::new(2026);
    let (rows, cols) = (512usize, 512usize);
    let bench_iters = 400usize;

    let dense_orig = DenseMatrix::random(rows, cols, &mut rng);
    let x: Vec<f32> = (0..cols).map(|_| rng.next_signed()).collect();

    // ========================================================================
    // 1. UNSTRUCTURED MAGNITUDE PRUNING (90% SPARSITY) + CSR SpMV
    // ========================================================================
    let mut dense_pruned = dense_orig.clone();
    let threshold = dense_pruned.prune_unstructured(0.90);
    let csr = CsrMatrix::from_dense(&dense_pruned);

    // Kiểm chứng kết quả CSR SpMV khớp tuyệt đối với Dense đã tỉa
    let y_dense_pruned = dense_pruned.matvec(&x);
    let y_csr = csr.spmv(&x);
    let max_diff = y_dense_pruned
        .iter()
        .zip(y_csr.iter())
        .map(|(a, b)| (a - b).abs())
        .fold(0.0f32, f32::max);
    assert!(max_diff < 1e-5, "CSR SpMV sai lech voi Dense!");

    // Đo tốc độ Dense MatVec vs CSR SpMV
    let t0 = Instant::now();
    let mut sink = 0.0f32;
    for _ in 0..bench_iters {
        sink += dense_pruned.matvec(&x)[0];
    }
    let dense_ms = t0.elapsed().as_secs_f64() * 1000.0;

    let t1 = Instant::now();
    for _ in 0..bench_iters {
        sink += csr.spmv(&x)[0];
    }
    let csr_ms = t1.elapsed().as_secs_f64() * 1000.0;

    let total_elems = rows * cols;
    let actual_sparsity = (1.0 - (csr.nnz() as f64 / total_elems as f64)) * 100.0;

    println!("=== 1. UNSTRUCTURED MAGNITUDE PRUNING + CSR ({rows}x{cols}) ===");
    println!(
        "  Nguong cat |w| <= {:.5} | Do thua thuc te: {:.1}% (nnz = {})",
        threshold,
        actual_sparsity,
        csr.nnz()
    );
    println!(
        "  Kiem chung CSR vs Dense  : max_diff = {:.8} (PASS)",
        max_diff
    );
    println!(
        "  Bo nho                   : {} KB (Dense) -> {} KB (CSR) [Nen {:.2}x]",
        dense_orig.memory_bytes() / 1024,
        csr.memory_bytes() / 1024,
        dense_orig.memory_bytes() as f64 / csr.memory_bytes() as f64
    );
    println!(
        "  Toc do ({bench_iters} lan chay)    : Dense = {:.2} ms | CSR SpMV = {:.2} ms [Nhanh hon {:.2}x]",
        dense_ms,
        csr_ms,
        dense_ms / csr_ms.max(1e-6)
    );

    // ========================================================================
    // 2. STRUCTURED CHANNEL PRUNING (CẮT 50% KÊNH YẾU NHẤT THEO L2-NORM)
    // ========================================================================
    let (structured_dense, kept_channels) = dense_orig.prune_structured_channels(0.50);

    let t2 = Instant::now();
    for _ in 0..bench_iters {
        sink += structured_dense.matvec(&x)[0];
    }
    let struct_ms = t2.elapsed().as_secs_f64() * 1000.0;

    println!("\n=== 2. STRUCTURED CHANNEL PRUNING (L2-NORM, CAT 50% KENH) ===");
    println!(
        "  Kich thuoc ma tran       : [{} x {}] -> [{} x {}] (giu {} kenh)",
        dense_orig.rows,
        dense_orig.cols,
        structured_dense.rows,
        structured_dense.cols,
        kept_channels.len()
    );
    println!(
        "  Bo nho                   : {} KB -> {} KB [Nen {:.2}x]",
        dense_orig.memory_bytes() / 1024,
        structured_dense.memory_bytes() / 1024,
        dense_orig.memory_bytes() as f64 / structured_dense.memory_bytes() as f64
    );
    println!(
        "  Toc do ({bench_iters} lan chay)    : Dense goc = {:.2} ms | Structured = {:.2} ms [Nhanh hon {:.2}x]",
        dense_ms,
        struct_ms,
        dense_ms / struct_ms.max(1e-6)
    );

    // Tránh compiler tối ưu hóa bỏ vòng lặp benchmark
    if sink.is_nan() {
        println!("sink={sink}");
    }
}

// Bước 3: Chạy kiểm chứng
// Bash

// cargo run --release
// Bạn sẽ thấy ở mức độ thưa 90%, CSR giảm dung lượng bộ nhớ gần 5x và chạy SpMV nhanh hơn nhiều lần so với Dense MatVec (với max_diff = 0.00000000), còn Structured Channel Pruning cắt gọn ma trận từ 512x512 xuống 256x512 giúp giảm đúng 2.0x bộ nhớ và tăng tốc trực tiếp ~2x ngay trên phép nhân ma trận đặc.

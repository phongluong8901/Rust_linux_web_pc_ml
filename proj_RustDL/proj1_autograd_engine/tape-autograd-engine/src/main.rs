// ============================================================================
// DỰ ÁN 1.1: TAPE-BASED AUTOGRAD ENGINE (THUẦN RUST)
// Ý tưởng cốt lõi: Thay vì dùng con trỏ Rc<RefCell<Node>> (chậm và dễ vướng
// Borrow Checker), ta dùng mẫu thiết kế Arena/Tape:
//   - Mọi Tensor đều nằm trong 1 mảng phẳng `Tape.tensors`.
//   - Bên ngoài chỉ cầm `TensorId(usize)` (chỉ số mảng) -> Copy siêu nhẹ.
//   - Mỗi phép toán forward sẽ ghi lại 1 bản ghi vào `Tape.ops`.
//   - Khi backward, chỉ cần duyệt ngược `Tape.ops` -> tự động đúng thứ tự topo!
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TensorId(usize);

#[derive(Debug, Clone)]
struct TensorData {
    data: Vec<f32>, // Dữ liệu phẳng (row-major)
    grad: Vec<f32>, // Đạo hàm d(Loss)/d(Tensor), cùng kích thước với `data`
    shape: Vec<usize>,
}

/// Danh sách các phép toán được ghi lên băng (Tape) để phát ngược lúc backward
#[derive(Debug, Clone)]
enum Op {
    Add {
        a: TensorId,
        b: TensorId,
        out: TensorId,
    },
    Mul {
        a: TensorId,
        b: TensorId,
        out: TensorId,
    },
    Sum {
        a: TensorId,
        out: TensorId,
    },
    MatMul {
        a: TensorId,
        b: TensorId,
        out: TensorId,
        m: usize,
        k: usize,
        n: usize,
    },
    Softmax {
        a: TensorId,
        out: TensorId,
        rows: usize,
        cols: usize,
    },
    LayerNorm {
        a: TensorId,
        out: TensorId,
        rows: usize,
        cols: usize,
        // Lưu sẵn 1/std của từng hàng ở lượt forward để backward không phải tính lại
        inv_stds: Vec<f32>,
    },
    Conv2d {
        x: TensorId,
        k: TensorId,
        out: TensorId,
        n: usize,
        c_in: usize,
        h: usize,
        w: usize,
        c_out: usize,
        kh: usize,
        kw: usize,
    },
}

struct Tape {
    tensors: Vec<TensorData>,
    ops: Vec<Op>,
}

impl Tape {
    fn new() -> Self {
        Self {
            tensors: Vec::new(),
            ops: Vec::new(),
        }
    }

    /// Cấp phát 1 Tensor mới vào Arena và trả về ID của nó
    fn tensor(&mut self, data: Vec<f32>, shape: Vec<usize>) -> TensorId {
        assert_eq!(
            data.len(),
            shape.iter().product::<usize>(),
            "Shape mismatch"
        );
        let id = TensorId(self.tensors.len());
        self.tensors.push(TensorData {
            grad: vec![0.0; data.len()], // Khởi tạo gradient = 0
            data,
            shape,
        });
        id
    }

    fn data(&self, id: TensorId) -> &[f32] {
        &self.tensors[id.0].data
    }
    fn grad(&self, id: TensorId) -> &[f32] {
        &self.tensors[id.0].grad
    }

    // ========================================================================
    // PHẦN 1: FORWARD PASS (Tính giá trị đầu ra + Ghi phép toán lên Tape)
    // ========================================================================

    /// Cộng từng phần tử: out = a + b
    fn add(&mut self, a: TensorId, b: TensorId) -> TensorId {
        assert_eq!(self.tensors[a.0].shape, self.tensors[b.0].shape);
        let shape = self.tensors[a.0].shape.clone();
        let data = self.tensors[a.0]
            .data
            .iter()
            .zip(&self.tensors[b.0].data)
            .map(|(x, y)| x + y)
            .collect();
        let out = self.tensor(data, shape);
        self.ops.push(Op::Add { a, b, out });
        out
    }

    /// Nhân từng phần tử (Hadamard product): out = a * b
    fn mul(&mut self, a: TensorId, b: TensorId) -> TensorId {
        assert_eq!(self.tensors[a.0].shape, self.tensors[b.0].shape);
        let shape = self.tensors[a.0].shape.clone();
        let data = self.tensors[a.0]
            .data
            .iter()
            .zip(&self.tensors[b.0].data)
            .map(|(x, y)| x * y)
            .collect();
        let out = self.tensor(data, shape);
        self.ops.push(Op::Mul { a, b, out });
        out
    }

    /// Tính tổng toàn bộ phần tử thành 1 số vô hướng (scalar) để làm Loss
    fn sum(&mut self, a: TensorId) -> TensorId {
        let total: f32 = self.tensors[a.0].data.iter().sum();
        let out = self.tensor(vec![total], vec![1]);
        self.ops.push(Op::Sum { a, out });
        out
    }

    /// Nhân ma trận 2D: A[m, k] @ B[k, n] -> Out[m, n]
    fn matmul(&mut self, a: TensorId, b: TensorId) -> TensorId {
        let (sa, sb) = (&self.tensors[a.0].shape, &self.tensors[b.0].shape);
        assert!(sa.len() == 2 && sb.len() == 2 && sa[1] == sb[0]);
        let (m, k, n) = (sa[0], sa[1], sb[1]);
        let (ad, bd) = (&self.tensors[a.0].data, &self.tensors[b.0].data);
        let mut out_data = vec![0.0; m * n];

        // Thứ tự vòng lặp i -> p -> j giúp đọc bộ nhớ `bd` và `out_data` tuần tự (cache-friendly)
        for i in 0..m {
            for p in 0..k {
                let a_ip = ad[i * k + p];
                for j in 0..n {
                    out_data[i * n + j] += a_ip * bd[p * n + j];
                }
            }
        }
        let out = self.tensor(out_data, vec![m, n]);
        self.ops.push(Op::MatMul { a, b, out, m, k, n });
        out
    }

    /// Softmax theo từng hàng trên ma trận 2D [rows, cols]
    fn softmax(&mut self, a: TensorId) -> TensorId {
        let s = &self.tensors[a.0].shape;
        assert_eq!(s.len(), 2, "softmax expects 2D [rows, cols]");
        let (rows, cols) = (s[0], s[1]);
        let ad = &self.tensors[a.0].data;
        let mut out_data = vec![0.0; rows * cols];

        for r in 0..rows {
            let row = &ad[r * cols..(r + 1) * cols];
            // Trừ đi max_v để tránh tràn số (overflow) khi tính exp()
            let max_v = row.iter().cloned().fold(f32::NEG_INFINITY, f32::max);
            let mut sum_exp = 0.0;
            for c in 0..cols {
                let e = (row[c] - max_v).exp();
                out_data[r * cols + c] = e;
                sum_exp += e;
            }
            for c in 0..cols {
                out_data[r * cols + c] /= sum_exp;
            }
        }
        let out = self.tensor(out_data, vec![rows, cols]);
        self.ops.push(Op::Softmax { a, out, rows, cols });
        out
    }

    /// LayerNorm theo từng hàng: y = (x - mean) / sqrt(var + eps)
    fn layernorm(&mut self, a: TensorId, eps: f32) -> TensorId {
        let s = &self.tensors[a.0].shape;
        assert_eq!(s.len(), 2, "layernorm expects 2D [rows, cols]");
        let (rows, cols) = (s[0], s[1]);
        let ad = &self.tensors[a.0].data;
        let mut out_data = vec![0.0; rows * cols];
        let mut inv_stds = vec![0.0; rows];

        for r in 0..rows {
            let row = &ad[r * cols..(r + 1) * cols];
            let mean: f32 = row.iter().sum::<f32>() / cols as f32;
            let var: f32 = row.iter().map(|&v| (v - mean) * (v - mean)).sum::<f32>() / cols as f32;
            let inv_std = 1.0 / (var + eps).sqrt();
            inv_stds[r] = inv_std; // Lưu lại để dùng khi backward
            for c in 0..cols {
                out_data[r * cols + c] = (row[c] - mean) * inv_std;
            }
        }
        let out = self.tensor(out_data, vec![rows, cols]);
        self.ops.push(Op::LayerNorm {
            a,
            out,
            rows,
            cols,
            inv_stds,
        });
        out
    }

    /// Tích chập 2D chuẩn NCHW (stride = 1, padding = 0):
    ///   x: [N, C_in, H, W]  (ảnh đầu vào)
    ///   k: [C_out, C_in, KH, KW]  (bộ lọc / kernel)
    ///   out: [N, C_out, H - KH + 1, W - KW + 1]
    fn conv2d(&mut self, x: TensorId, k: TensorId) -> TensorId {
        let (sx, sk) = (&self.tensors[x.0].shape, &self.tensors[k.0].shape);
        assert!(sx.len() == 4 && sk.len() == 4 && sx[1] == sk[1]);
        let (n, c_in, h, w) = (sx[0], sx[1], sx[2], sx[3]);
        let (c_out, kh, kw) = (sk[0], sk[2], sk[3]);
        let (h_out, w_out) = (h - kh + 1, w - kw + 1);

        let (xd, kd) = (&self.tensors[x.0].data, &self.tensors[k.0].data);
        let mut out_data = vec![0.0; n * c_out * h_out * w_out];

        for b in 0..n {
            for oc in 0..c_out {
                for oh in 0..h_out {
                    for ow in 0..w_out {
                        let mut acc = 0.0;
                        // Trượt cửa sổ kernel [kh, kw] qua toàn bộ kênh đầu vào c_in
                        for ic in 0..c_in {
                            for r in 0..kh {
                                for c in 0..kw {
                                    // Đổi tọa độ 4D -> chỉ số mảng 1D phẳng
                                    let x_idx = ((b * c_in + ic) * h + (oh + r)) * w + (ow + c);
                                    let k_idx = ((oc * c_in + ic) * kh + r) * kw + c;
                                    acc += xd[x_idx] * kd[k_idx];
                                }
                            }
                        }
                        let o_idx = ((b * c_out + oc) * h_out + oh) * w_out + ow;
                        out_data[o_idx] = acc;
                    }
                }
            }
        }
        let out = self.tensor(out_data, vec![n, c_out, h_out, w_out]);
        self.ops.push(Op::Conv2d {
            x,
            k,
            out,
            n,
            c_in,
            h,
            w,
            c_out,
            kh,
            kw,
        });
        out
    }

    // ========================================================================
    // PHẦN 2: BACKWARD PASS (Lan truyền ngược theo Quy tắc dây chuyền)
    // Quy tắc vàng: Luôn dùng `+=` (cộng dồn) khi cập nhật grad, vì 1 tensor
    // có thể được dùng làm đầu vào cho nhiều nhánh khác nhau trong đồ thị.
    // ========================================================================

    fn backward(&mut self, loss: TensorId) {
        assert_eq!(self.tensors[loss.0].data.len(), 1, "loss must be scalar");
        // Đạo hàm của Loss theo chính nó luôn bằng 1.0: dL/dL = 1
        self.tensors[loss.0].grad[0] = 1.0;

        // Duyệt ngược băng ghi (từ phép toán cuối về phép toán đầu)
        for op in self.ops.clone().iter().rev() {
            match op {
                // out = a + b  =>  da += dout,  db += dout
                Op::Add { a, b, out } => {
                    let go = self.tensors[out.0].grad.clone();
                    for (ga, &g) in self.tensors[a.0].grad.iter_mut().zip(&go) {
                        *ga += g;
                    }
                    for (gb, &g) in self.tensors[b.0].grad.iter_mut().zip(&go) {
                        *gb += g;
                    }
                }

                // out = a * b  =>  da += dout * b,  db += dout * a
                Op::Mul { a, b, out } => {
                    let go = self.tensors[out.0].grad.clone();
                    let (ad, bd) = (
                        self.tensors[a.0].data.clone(),
                        self.tensors[b.0].data.clone(),
                    );
                    for i in 0..go.len() {
                        self.tensors[a.0].grad[i] += go[i] * bd[i];
                        self.tensors[b.0].grad[i] += go[i] * ad[i];
                    }
                }

                // out = sum(a) =>  mọi phần tử của a đều nhận cùng 1 gradient `g`
                Op::Sum { a, out } => {
                    let g = self.tensors[out.0].grad[0];
                    for ga in &mut self.tensors[a.0].grad {
                        *ga += g;
                    }
                }

                // Out = A @ B
                //   dA = dOut @ B^T   ([m, n] @ [n, k] -> [m, k])
                //   dB = A^T @ dOut   ([k, m] @ [m, n] -> [k, n])
                Op::MatMul { a, b, out, m, k, n } => {
                    let go = self.tensors[out.0].grad.clone();
                    let (ad, bd) = (
                        self.tensors[a.0].data.clone(),
                        self.tensors[b.0].data.clone(),
                    );
                    for i in 0..*m {
                        for p in 0..*k {
                            let mut s = 0.0;
                            for j in 0..*n {
                                s += go[i * n + j] * bd[p * n + j];
                            }
                            self.tensors[a.0].grad[i * k + p] += s;
                        }
                    }
                    for p in 0..*k {
                        for j in 0..*n {
                            let mut s = 0.0;
                            for i in 0..*m {
                                s += ad[i * k + p] * go[i * n + j];
                            }
                            self.tensors[b.0].grad[p * n + j] += s;
                        }
                    }
                }

                // Đạo hàm Softmax (Vector-Jacobian Product không cần tạo ma trận Jacobian):
                //   dx_i = y_i * (dy_i - sum_j(dy_j * y_j))
                Op::Softmax { a, out, rows, cols } => {
                    let go = self.tensors[out.0].grad.clone();
                    let y = self.tensors[out.0].data.clone();
                    for r in 0..*rows {
                        let mut dot = 0.0;
                        for c in 0..*cols {
                            dot += go[r * cols + c] * y[r * cols + c];
                        }
                        for c in 0..*cols {
                            let idx = r * cols + c;
                            self.tensors[a.0].grad[idx] += y[idx] * (go[idx] - dot);
                        }
                    }
                }

                // Đạo hàm LayerNorm (rút gọn theo x_hat = out):
                //   dx = inv_std * (dy - mean(dy) - x_hat * mean(dy * x_hat))
                Op::LayerNorm {
                    a,
                    out,
                    rows,
                    cols,
                    inv_stds,
                } => {
                    let go = self.tensors[out.0].grad.clone();
                    let x_hat = self.tensors[out.0].data.clone();
                    for r in 0..*rows {
                        let (mut sum_g, mut sum_gx) = (0.0, 0.0);
                        for c in 0..*cols {
                            let idx = r * cols + c;
                            sum_g += go[idx];
                            sum_gx += go[idx] * x_hat[idx];
                        }
                        let mean_g = sum_g / *cols as f32;
                        let mean_gx = sum_gx / *cols as f32;
                        for c in 0..*cols {
                            let idx = r * cols + c;
                            self.tensors[a.0].grad[idx] +=
                                inv_stds[r] * (go[idx] - mean_g - x_hat[idx] * mean_gx);
                        }
                    }
                }

                // Đạo hàm Conv2d: Mỗi tích x_idx * k_idx ở forward đóng góp trực tiếp vào out[o_idx]
                // => dX[x_idx] += g * K[k_idx]  và  dK[k_idx] += g * X[x_idx]
                Op::Conv2d {
                    x,
                    k,
                    out,
                    n,
                    c_in,
                    h,
                    w,
                    c_out,
                    kh,
                    kw,
                } => {
                    let (h_out, w_out) = (h - kh + 1, w - kw + 1);
                    let go = self.tensors[out.0].grad.clone();
                    let (xd, kd) = (
                        self.tensors[x.0].data.clone(),
                        self.tensors[k.0].data.clone(),
                    );
                    for b in 0..*n {
                        for oc in 0..*c_out {
                            for oh in 0..h_out {
                                for ow in 0..w_out {
                                    let g = go[((b * c_out + oc) * h_out + oh) * w_out + ow];
                                    for ic in 0..*c_in {
                                        for r in 0..*kh {
                                            for c in 0..*kw {
                                                let x_idx =
                                                    ((b * c_in + ic) * h + (oh + r)) * w + (ow + c);
                                                let k_idx = ((oc * c_in + ic) * kh + r) * kw + c;
                                                self.tensors[x.0].grad[x_idx] += g * kd[k_idx];
                                                self.tensors[k.0].grad[k_idx] += g * xd[x_idx];
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

// ============================================================================
// PHẦN 3: GRADIENT CHECKING (Kiểm chứng bằng Đạo hàm số - Finite Difference)
// Công thức sai phân trung tâm: f'(p) ≈ (f(p + eps) - f(p - eps)) / (2 * eps)
// Nếu sai số giữa Autograd và Đạo hàm số < 1e-3 thì công thức backward chuẩn!
// ============================================================================

fn check_grad<F>(name: &str, params: &[f32], auto_grad: &[f32], f: F)
where
    F: Fn(&[f32]) -> f32,
{
    let eps = 1e-4;
    let mut max_err: f32 = 0.0;
    for i in 0..params.len() {
        let (mut p_plus, mut p_minus) = (params.to_vec(), params.to_vec());
        p_plus[i] += eps;
        p_minus[i] -= eps;
        let num_grad = (f(&p_plus) - f(&p_minus)) / (2.0 * eps);
        max_err = max_err.max((num_grad - auto_grad[i]).abs());
    }
    println!(
        "[{name:18}] max_err = {max_err:.8} -> {}",
        if max_err < 1e-3 { "PASS" } else { "FAIL" }
    );
    assert!(max_err < 1e-3, "Gradient check failed for {name}");
}

fn main() {
    // --- Test 1: Chuỗi MatMul -> LayerNorm -> Softmax -> Mul -> Sum ---
    let x_data = vec![1.0, -2.0, 0.5, 0.3, 1.5, -0.7]; // [2, 3]
    let w_data = vec![0.4, -0.2, 0.7, 0.1, -0.5, 0.3, 0.2, 0.8, -0.4]; // [3, 3]
    let target = vec![0.1, 0.6, 0.3, 0.7, 0.2, 0.1]; // [2, 3]

    let run_mlp = |w_in: &[f32]| {
        let mut t = Tape::new();
        let x = t.tensor(x_data.clone(), vec![2, 3]);
        let w = t.tensor(w_in.to_vec(), vec![3, 3]);
        let y = t.tensor(target.clone(), vec![2, 3]);
        let h = t.matmul(x, w);
        let ln = t.layernorm(h, 1e-5);
        let sm = t.softmax(ln);
        let prod = t.mul(sm, y);
        let loss = t.sum(prod);
        (t, w, loss)
    };

    let (mut t, w_id, loss_id) = run_mlp(&w_data);
    t.backward(loss_id);
    check_grad("MatMul+LN+Softmax", &w_data, t.grad(w_id), |w| {
        let (t, _, l) = run_mlp(w);
        t.data(l)[0]
    });

    // --- Test 2: Conv2d -> Square -> Sum ---
    let img = vec![1.0, 2.0, 0.5, -1.0, 0.3, 1.2, -0.4, 2.0, 0.8]; // [1, 1, 3, 3]
    let ker = vec![0.5, -0.3, 0.2, 0.8]; // [1, 1, 2, 2]

    let run_conv = |k_in: &[f32]| {
        let mut t = Tape::new();
        let x = t.tensor(img.clone(), vec![1, 1, 3, 3]);
        let k = t.tensor(k_in.to_vec(), vec![1, 1, 2, 2]);
        let c = t.conv2d(x, k);
        let sq = t.mul(c, c);
        let loss = t.sum(sq);
        (t, k, loss)
    };

    let (mut tc, k_id, closs_id) = run_conv(&ker);
    tc.backward(closs_id);
    check_grad("Conv2d", &ker, tc.grad(k_id), |k| {
        let (t, _, l) = run_conv(k);
        t.data(l)[0]
    });
}

// Bash

// cargo run

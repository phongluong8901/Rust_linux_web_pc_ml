// ============================================================================
// DỰ ÁN 1.3: ACTIVATION CHECKPOINTING (GRADIENT CHECKPOINTING - THUẦN RUST)
//
// Vấn đề trong thực tế (LLM / CNN sâu):
//   - Trọng số mô hình đôi khi chỉ tốn vài GB VRAM, nhưng ACTIVATION trung gian
//     lưu lại từ lượt Forward (để dùng cho Backward) lại tốn hàng chục GB!
//   - Với mạng có L lớp: Standard Backprop phải giữ toàn bộ L activation -> O(L) RAM.
//
// Kỹ thuật Gradient Checkpointing (Chen et al., 2016):
//   - Đánh đổi: Thêm ~33% thời gian tính toán (1 lượt forward phụ) để tiết kiệm
//     60-80% bộ nhớ VRAM.
//   - Cách làm: Chia L lớp thành các đoạn (segment) có độ dài K ≈ sqrt(L).
//     1. Forward pass: Chỉ lưu lại activation ở ĐẦU mỗi đoạn (checkpoint).
//        Các activation nằm bên trong đoạn sẽ bị vứt bỏ ngay sau khi tính xong.
//     2. Backward pass (đi ngược từ đoạn cuối về đoạn đầu):
//        - Lấy checkpoint đầu đoạn, chạy lại Forward cục bộ cho K lớp của đoạn đó
//          để tái tạo các activation cần thiết.
//        - Chạy Backward cho K lớp đó, xong giải phóng ngay bộ nhớ cục bộ.
//   - Bộ nhớ đỉnh (Peak Memory): O(L/K + K) = O(sqrt(L)) thay vì O(L)!
// ============================================================================

/// Một lớp tuyến tính + kích hoạt Tanh: y = tanh(W * x)
/// Dùng ma trận vuông [D, D] để dễ xếp chồng hàng chục lớp sâu.
struct TanhLayer {
    w: Vec<f32>, // [D, D] lưu phẳng
    d: usize,
}

impl TanhLayer {
    fn new(d: usize, seed: usize) -> Self {
        // Khởi tạo trọng số nhỏ ổn định (tương tự Xavier) để không bị bùng nổ/tiêu biến
        let mut w = Vec::with_capacity(d * d);
        let scale = 1.0 / (d as f32).sqrt();
        for i in 0..(d * d) {
            // Tạo số giả ngẫu nhiên đơn giản, tái lập được (deterministic)
            let v = ((seed * 31 + i * 17) % 100) as f32 / 50.0 - 1.0;
            w.push(v * scale);
        }
        Self { w, d }
    }

    /// Forward: trả về y = tanh(W * x)
    fn forward(&self, x: &[f32]) -> Vec<f32> {
        let mut y = vec![0.0; self.d];
        for r in 0..self.d {
            let mut sum = 0.0;
            for c in 0..self.d {
                sum += self.w[r * self.d + c] * x[c];
            }
            y[r] = sum.tanh();
        }
        y
    }

    /// Backward: nhận đầu vào `x`, đầu ra `y` và gradient từ lớp sau `dy`.
    /// Trả về: (dx để truyền tiếp về lớp trước, dw để cập nhật trọng số lớp này).
    ///
    /// Công thức toán:
    ///   z = W * x,  y = tanh(z)
    ///   dz = dy * (1 - y^2)         (đạo hàm của tanh)
    ///   dW[r, c] = dz[r] * x[c]     (outer product)
    ///   dx[c] = sum_r(W[r, c] * dz[r])
    fn backward(&self, x: &[f32], y: &[f32], dy: &[f32]) -> (Vec<f32>, Vec<f32>) {
        let mut dz = vec![0.0; self.d];
        for r in 0..self.d {
            dz[r] = dy[r] * (1.0 - y[r] * y[r]);
        }

        let mut dw = vec![0.0; self.d * self.d];
        let mut dx = vec![0.0; self.d];
        for r in 0..self.d {
            for c in 0..self.d {
                dw[r * self.d + c] = dz[r] * x[c];
                dx[c] += self.w[r * self.d + c] * dz[r];
            }
        }
        (dx, dw)
    }
}

/// Struct theo dõi thống kê tài nguyên (số vector activation tối đa lưu cùng lúc & số lượt forward)
struct RunStats {
    grads_w: Vec<Vec<f32>>,
    grad_x0: Vec<f32>,
    peak_activations_stored: usize,
    total_forward_calls: usize,
}

// ============================================================================
// CÁCH 1: STANDARD BACKPROP (Lưu toàn bộ activation của mọi lớp)
// ============================================================================
fn run_standard(layers: &[TanhLayer], x0: &[f32]) -> RunStats {
    let num_layers = layers.len();
    let mut activations = Vec::with_capacity(num_layers + 1);
    activations.push(x0.to_vec());

    // 1. Forward toàn bộ mạng và GIỮ LẠI mọi đầu ra trung gian
    for layer in layers {
        let next = layer.forward(activations.last().unwrap());
        activations.push(next);
    }

    // Đỉnh bộ nhớ: phải giữ cùng lúc tất cả (L + 1) vector activation
    let peak_activations_stored = activations.len();
    let total_forward_calls = num_layers;

    // 2. Loss giả định: L = 0.5 * sum(y_last^2)  =>  dL/dy_last = y_last
    let mut dy = activations.last().unwrap().clone();
    let mut grads_w = vec![Vec::new(); num_layers];

    // 3. Backward ngược từ lớp cuối về lớp 0
    for i in (0..num_layers).rev() {
        let (dx, dw) = layers[i].backward(&activations[i], &activations[i + 1], &dy);
        grads_w[i] = dw;
        dy = dx;
    }

    RunStats {
        grads_w,
        grad_x0: dy,
        peak_activations_stored,
        total_forward_calls,
    }
}

// ============================================================================
// CÁCH 2: ACTIVATION CHECKPOINTING (Chỉ lưu các mốc cách nhau `seg_size` lớp)
// ============================================================================
fn run_checkpointed(layers: &[TanhLayer], x0: &[f32], seg_size: usize) -> RunStats {
    let num_layers = layers.len();
    let mut total_forward_calls = 0;

    // 1. Forward pass: CHỈ lưu checkpoint ở các vị trí 0, seg_size, 2*seg_size, ...
    let mut checkpoints: Vec<(usize, Vec<f32>)> = Vec::new();
    let mut curr = x0.to_vec();

    for (i, layer) in layers.iter().enumerate() {
        if i % seg_size == 0 {
            checkpoints.push((i, curr.clone()));
        }
        curr = layer.forward(&curr);
        total_forward_calls += 1;
        // Lưu ý: `curr` của lớp trước đó bị ghi đè và giải phóng ngay -> không tốn RAM!
    }

    // Loss giả định: L = 0.5 * sum(y_last^2) => dL/dy_last = y_last
    let mut dy = curr;
    let mut grads_w = vec![Vec::new(); num_layers];
    let mut peak_activations_stored = checkpoints.len();

    // 2. Backward pass: Duyệt ngược từng đoạn (segment)
    for seg_idx in (0..checkpoints.len()).rev() {
        let (start_layer, ref start_act) = checkpoints[seg_idx];
        let end_layer = (start_layer + seg_size).min(num_layers);

        // --- BƯỚC RECOMPUTE (TÍNH LẠI) ---
        // Chỉ tái tạo activation cục bộ cho đúng `seg_size` lớp trong đoạn này
        let mut local_acts = Vec::with_capacity(end_layer - start_layer + 1);
        local_acts.push(start_act.clone());

        for i in start_layer..end_layer {
            let next = layers[i].forward(local_acts.last().unwrap());
            total_forward_calls += 1;
            local_acts.push(next);
        }

        // Cập nhật đỉnh bộ nhớ: số checkpoint đang giữ + số activation cục bộ đang dùng
        let current_stored = checkpoints.len() + local_acts.len();
        peak_activations_stored = peak_activations_stored.max(current_stored);

        // --- BƯỚC BACKWARD CỤC BỘ ---
        for i in (start_layer..end_layer).rev() {
            let local_i = i - start_layer;
            let (dx, dw) = layers[i].backward(&local_acts[local_i], &local_acts[local_i + 1], &dy);
            grads_w[i] = dw;
            dy = dx;
        }
        // Ra khỏi vòng lặp này, `local_acts` tự động bị Drop (giải phóng bộ nhớ)!
    }

    RunStats {
        grads_w,
        grad_x0: dy,
        peak_activations_stored,
        total_forward_calls,
    }
}

fn main() {
    let num_layers = 36; // Mạng sâu 36 lớp
    let hidden_dim = 64; // Kích thước vector ẩn mỗi lớp
    let seg_size = 6; // sqrt(36) = 6 lớp mỗi đoạn checkpoint

    let layers: Vec<TanhLayer> = (0..num_layers)
        .map(|i| TanhLayer::new(hidden_dim, i + 1))
        .collect();
    let x0: Vec<f32> = (0..hidden_dim).map(|i| (i as f32 * 0.1).sin()).collect();

    let std_res = run_standard(&layers, &x0);
    let ckpt_res = run_checkpointed(&layers, &x0, seg_size);

    // 1. Kiểm chứng độ chính xác: Gradient của 2 cách phải GIỐNG HỆT NHAU
    let mut max_diff: f32 = 0.0;
    for (g1, g2) in std_res.grad_x0.iter().zip(&ckpt_res.grad_x0) {
        max_diff = max_diff.max((g1 - g2).abs());
    }
    for l in 0..num_layers {
        for (w1, w2) in std_res.grads_w[l].iter().zip(&ckpt_res.grads_w[l]) {
            max_diff = max_diff.max((w1 - w2).abs());
        }
    }

    // 2. Tính phần trăm bộ nhớ tiết kiệm được
    let mem_saved_pct = (1.0
        - ckpt_res.peak_activations_stored as f32 / std_res.peak_activations_stored as f32)
        * 100.0;

    println!(
        "=== SO SANH STANDARD vs ACTIVATION CHECKPOINTING ({num_layers} lop, D={hidden_dim}) ==="
    );
    println!(
        "Standard Backprop     : peak_acts = {:2} | forward_calls = {:2}",
        std_res.peak_activations_stored, std_res.total_forward_calls
    );
    println!(
        "Gradient Checkpointing: peak_acts = {:2} | forward_calls = {:2}",
        ckpt_res.peak_activations_stored, ckpt_res.total_forward_calls
    );
    println!("-> Tiet kiem bo nho activation: {:.1}%", mem_saved_pct);
    println!("-> Sai lech gradient lon nhat : {:.10}", max_diff);
    assert!(max_diff < 1e-6, "Gradient mismatch!");
    println!("-> KET QUA: PASS (Gradient khop tuyet doi!)");
}

// cargo run

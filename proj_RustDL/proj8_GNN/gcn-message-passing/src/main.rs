use burn::backend::{Autodiff, NdArray};
use burn::nn::loss::CrossEntropyLossConfig;
use burn::nn::{Linear, LinearConfig, Relu};
use burn::optim::{AdamConfig, GradientsParams, Optimizer};
use burn::prelude::*;
use burn::tensor::activation::{leaky_relu, softmax};
use burn::tensor::TensorData;

// ============================================================================
// DỰ ÁN 8.1: GRAPH CONVOLUTIONAL NETWORK (GCN) & GRAPH ATTENTION (GAT) (BURN)
//
// Cơ chế Truyền tin (Message Passing) trên đồ thị G = (V, E):
//   Mỗi nút i cập nhật vector biểu diễn h_i bằng cách gom tin nhắn từ các nút
//   hàng xóm N(i) và chính nó (self-loop):
//
// 1. GCN (Kipf & Welling, 2017): Trọng số hàng xóm cố định theo bậc nút (degree)
//      A_tilde = A + I                          (thêm self-loop)
//      A_hat   = D_tilde^(-1/2) @ A_tilde @ D_tilde^(-1/2)
//      H^(l+1) = Activation( A_hat @ (H^(l) @ W) )
//
// 2. GAT (Velickovic et al., 2018): Học trọng số chú ý (Attention) động cho từng cạnh
//      h_i      = W * x_i
//      e_ij     = LeakyReLU( a_l^T * h_i + a_r^T * h_j )   (tách từ a^T [h_i || h_j])
//      alpha_ij = Softmax_j( e_ij + mask_ij )              (chỉ tính trên hàng xóm)
//      h'_i     = sum_{j in N(i)} alpha_ij * h_j
// ============================================================================

/// Lớp GCN (Graph Convolutional Layer)
#[derive(Module, Debug)]
struct GcnLayer<B: Backend> {
    linear: Linear<B>,
}

impl<B: Backend> GcnLayer<B> {
    fn new(in_dim: usize, out_dim: usize, device: &B::Device) -> Self {
        Self {
            linear: LinearConfig::new(in_dim, out_dim).init(device),
        }
    }

    /// Message Passing: H_out = A_hat @ (X @ W)
    fn forward(&self, x: Tensor<B, 2>, a_hat: Tensor<B, 2>) -> Tensor<B, 2> {
        let support = self.linear.forward(x); // [N, out_dim]
        a_hat.matmul(support) // Gom tin nhắn từ hàng xóm: [N, out_dim]
    }
}

/// Mạng GCN 2 tầng (truyền tin bán kính 2-hop trên đồ thị)
#[derive(Module, Debug)]
struct GcnNet<B: Backend> {
    gc1: GcnLayer<B>,
    gc2: GcnLayer<B>,
    relu: Relu,
}

impl<B: Backend> GcnNet<B> {
    fn new(in_dim: usize, hidden_dim: usize, num_classes: usize, device: &B::Device) -> Self {
        Self {
            gc1: GcnLayer::new(in_dim, hidden_dim, device),
            gc2: GcnLayer::new(hidden_dim, num_classes, device),
            relu: Relu::new(),
        }
    }

    fn forward(&self, x: Tensor<B, 2>, a_hat: Tensor<B, 2>) -> Tensor<B, 2> {
        let h = self.relu.forward(self.gc1.forward(x, a_hat.clone()));
        self.gc2.forward(h, a_hat)
    }
}

/// Lớp GAT (Graph Attention Layer)
#[derive(Module, Debug)]
struct GatLayer<B: Backend> {
    w_proj: Linear<B>, // Chiếu đặc trưng: in_dim -> out_dim
    attn_l: Linear<B>, // Trọng số chú ý phía nút nguồn: out_dim -> 1
    attn_r: Linear<B>, // Trọng số chú ý phía nút đích:  out_dim -> 1
}

impl<B: Backend> GatLayer<B> {
    fn new(in_dim: usize, out_dim: usize, device: &B::Device) -> Self {
        Self {
            w_proj: LinearConfig::new(in_dim, out_dim)
                .with_bias(false)
                .init(device),
            attn_l: LinearConfig::new(out_dim, 1).with_bias(false).init(device),
            attn_r: LinearConfig::new(out_dim, 1).with_bias(false).init(device),
        }
    }

    /// Message Passing có trọng số Attention động trên các cạnh tồn tại
    fn forward(&self, x: Tensor<B, 2>, adj_mask: Tensor<B, 2>) -> Tensor<B, 2> {
        // 1. Chiếu tuyến tính đặc trưng các nút: h [N, out_dim]
        let h = self.w_proj.forward(x);

        // 2. Tính điểm chú ý cho mọi cặp (i, j) bằng tách tuyến tính:
        //    e_ij = LeakyReLU(a_l^T h_i + a_r^T h_j) -> [N, N]
        let e_l = self.attn_l.forward(h.clone()); // [N, 1]
        let e_r = self.attn_r.forward(h.clone()); // [N, 1]
        let e = leaky_relu(e_l + e_r.transpose(), 0.2);

        // 3. Áp mặt nạ đồ thị (không có cạnh -> -1e9) rồi Softmax theo từng hàng
        let alpha = softmax(e + adj_mask, 1); // [N, N]

        // 4. Tổng hợp tin nhắn theo trọng số chú ý vừa học
        alpha.matmul(h) // [N, out_dim]
    }
}

/// Mạng GAT 2 tầng
#[derive(Module, Debug)]
struct GatNet<B: Backend> {
    gat1: GatLayer<B>,
    gat2: GatLayer<B>,
    relu: Relu,
}

impl<B: Backend> GatNet<B> {
    fn new(in_dim: usize, hidden_dim: usize, num_classes: usize, device: &B::Device) -> Self {
        Self {
            gat1: GatLayer::new(in_dim, hidden_dim, device),
            gat2: GatLayer::new(hidden_dim, num_classes, device),
            relu: Relu::new(),
        }
    }

    fn forward(&self, x: Tensor<B, 2>, adj_mask: Tensor<B, 2>) -> Tensor<B, 2> {
        let h = self.relu.forward(self.gat1.forward(x, adj_mask.clone()));
        self.gat2.forward(h, adj_mask)
    }
}

/// Từ danh sách cạnh thưa (edge_list), dựng:
///   - `a_hat`:    Ma trận kề chuẩn hóa đối xứng D^(-1/2) (A + I) D^(-1/2) cho GCN
///   - `adj_mask`: Mặt nạ 0.0 (có cạnh / self-loop) và -1e9 (không có cạnh) cho GAT
fn build_graph_matrices<B: Backend>(
    num_nodes: usize,
    edges: &[(usize, usize)],
    device: &B::Device,
) -> (Tensor<B, 2>, Tensor<B, 2>) {
    let mut adj = vec![0.0f32; num_nodes * num_nodes];

    // Thêm self-loop cho mọi nút (mỗi nút luôn giữ thông tin của chính mình)
    for i in 0..num_nodes {
        adj[i * num_nodes + i] = 1.0;
    }
    // Thêm các cạnh vô hướng từ danh sách cạnh thưa
    for &(u, v) in edges {
        adj[u * num_nodes + v] = 1.0;
        adj[v * num_nodes + u] = 1.0;
    }

    // Tính bậc nút D_i và D_i^(-1/2)
    let mut deg_inv_sqrt = vec![0.0f32; num_nodes];
    for i in 0..num_nodes {
        let deg: f32 = (0..num_nodes).map(|j| adj[i * num_nodes + j]).sum();
        deg_inv_sqrt[i] = 1.0 / deg.sqrt();
    }

    let mut a_hat_vec = vec![0.0f32; num_nodes * num_nodes];
    let mut mask_vec = vec![-1e9f32; num_nodes * num_nodes];
    for i in 0..num_nodes {
        for j in 0..num_nodes {
            let val = adj[i * num_nodes + j];
            if val > 0.0 {
                a_hat_vec[i * num_nodes + j] = deg_inv_sqrt[i] * val * deg_inv_sqrt[j];
                mask_vec[i * num_nodes + j] = 0.0;
            }
        }
    }

    let a_hat = Tensor::from_data(TensorData::new(a_hat_vec, [num_nodes, num_nodes]), device);
    let adj_mask = Tensor::from_data(TensorData::new(mask_vec, [num_nodes, num_nodes]), device);
    (a_hat, adj_mask)
}

fn evaluate_all<B: Backend>(logits: Tensor<B, 2>, true_labels: &[i64]) -> (f32, Vec<i64>) {
    let n = true_labels.len();
    let preds: Vec<i64> = logits.argmax(1).reshape([n]).into_data().to_vec().unwrap();
    let correct = preds
        .iter()
        .zip(true_labels.iter())
        .filter(|(p, t)| p == t)
        .count();
    ((correct as f32 / n as f32) * 100.0, preds)
}

fn main() {
    type MyBackend = Autodiff<NdArray<f32>>;
    let device = Default::default();

    // ========================================================================
    // ĐỒ THỊ 2 CỘNG ĐỒNG (12 NÚT):
    //   - Cộng đồng 0: nút 0..=5 (liên kết dày đặc với nhau)
    //   - Cộng đồng 1: nút 6..=11 (liên kết dày đặc với nhau)
    //   - Chỉ có 1 cạnh cầu nối (5 -- 6) giữa hai cộng đồng.
    //   - Đặc trưng đầu vào X là ma trận đơn vị I_12 (nút không biết trước cộng đồng).
    //   - BÁN GIÁM SÁT: Chỉ cung cấp nhãn cho đúng 2 nút: nút 0 (class 0) & nút 11 (class 1)!
    // ========================================================================
    let num_nodes = 12;
    let edges = vec![
        // Cộng đồng 0
        (0, 1),
        (0, 2),
        (0, 3),
        (1, 2),
        (1, 4),
        (2, 3),
        (2, 5),
        (3, 4),
        (4, 5),
        // Cộng đồng 1
        (6, 7),
        (6, 8),
        (7, 8),
        (7, 9),
        (8, 10),
        (9, 10),
        (9, 11),
        (10, 11),
        (8, 11),
        // Cầu nối giữa 2 cộng đồng
        (5, 6),
    ];
    let true_labels: Vec<i64> = (0..num_nodes).map(|i| if i < 6 { 0 } else { 1 }).collect();

    let (a_hat, adj_mask) = build_graph_matrices::<MyBackend>(num_nodes, &edges, &device);

    // Ma trận đặc trưng ban đầu: One-hot [12, 12]
    let mut eye = vec![0.0f32; num_nodes * num_nodes];
    for i in 0..num_nodes {
        eye[i * num_nodes + i] = 1.0;
    }
    let x =
        Tensor::<MyBackend, 2>::from_data(TensorData::new(eye, [num_nodes, num_nodes]), &device);

    // Chỉ lấy 2 nút có nhãn để tính Loss (nút 0 và nút 11)
    let train_idx =
        Tensor::<MyBackend, 1, Int>::from_data(TensorData::new(vec![0i64, 11], [2]), &device);
    let train_y =
        Tensor::<MyBackend, 1, Int>::from_data(TensorData::new(vec![0i64, 1], [2]), &device);
    let ce_loss = CrossEntropyLossConfig::new().init(&device);

    // ========================================================================
    // 1. HUẤN LUYỆN GCN (2 TẦNG)
    // ========================================================================
    println!("=== 1. TRAIN GCN (2-LAYER MESSAGE PASSING, CHI CO 2 NUT GAN NHAN) ===");
    let mut gcn = GcnNet::<MyBackend>::new(num_nodes, 16, 2, &device);
    let mut opt_gcn = AdamConfig::new().init();

    for step in 1..=100 {
        let logits = gcn.forward(x.clone(), a_hat.clone());
        let train_logits = logits.select(0, train_idx.clone());
        let loss = ce_loss.forward(train_logits, train_y.clone());

        let grads = GradientsParams::from_grads(loss.backward(), &gcn);
        gcn = opt_gcn.step(0.03, gcn, grads);

        if step == 1 || step == 100 {
            println!("  Step {:3}: train_loss = {:.5}", step, loss.into_scalar());
        }
    }
    let (gcn_acc, gcn_preds) = evaluate_all(gcn.forward(x.clone(), a_hat), &true_labels);
    println!(
        "  -> GCN All-Nodes Accuracy: {:5.1}% | Preds: {:?}\n",
        gcn_acc, gcn_preds
    );

    // ========================================================================
    // 2. HUẤN LUYỆN GAT (2 TẦNG GRAPH ATTENTION)
    // ========================================================================
    println!("=== 2. TRAIN GAT (2-LAYER GRAPH ATTENTION, CHI CO 2 NUT GAN NHAN) ===");
    let mut gat = GatNet::<MyBackend>::new(num_nodes, 16, 2, &device);
    let mut opt_gat = AdamConfig::new().init();

    for step in 1..=100 {
        let logits = gat.forward(x.clone(), adj_mask.clone());
        let train_logits = logits.select(0, train_idx.clone());
        let loss = ce_loss.forward(train_logits, train_y.clone());

        let grads = GradientsParams::from_grads(loss.backward(), &gat);
        gat = opt_gat.step(0.03, gat, grads);

        if step == 1 || step == 100 {
            println!("  Step {:3}: train_loss = {:.5}", step, loss.into_scalar());
        }
    }
    let (gat_acc, gat_preds) = evaluate_all(gat.forward(x, adj_mask), &true_labels);
    println!(
        "  -> GAT All-Nodes Accuracy: {:5.1}% | Preds: {:?}",
        gat_acc, gat_preds
    );
    println!("  -> Ground Truth Labels   : {:?}", true_labels);
}

// Bước 3: Chạy kiểm chứng
// Bash

// cargo run --release
// Bạn sẽ thấy dù chỉ có duy nhất 2 nút ở 2 đầu (0 và 11) được cấp nhãn lúc train, sau 100 bước truyền tin qua 2 tầng đồ thị, cả GCN và GAT đều lan truyền thông tin chính xác ra toàn bộ 12 nút ([0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 1, 1], đạt 100.0%).

// Sang Bước 2 (bước cuối của micrograd-rs): dựng mạng nơ-ron nhiều lớp (Neuron $\rightarrow$ Layer $\rightarrow$ MLP) ngay trên lõi Value vừa viết và huấn luyện giải bài toán phân loại phi tuyến XOR bằng vòng lặp Gradient Descent (vẫn thuần Rust, 0 crate ngoài).

// Trước khi đọc code, bạn chỉ cần nắm 3 ý mới của Bước 2:

// Cấu trúc phân cấp của mạng MLP:
// Neuron: Giữ danh sách trọng số w (mỗi đầu vào 1 trọng số) và độ lệch b. Tính tổng có trọng số $\sum (w_i \cdot x_i) + b$, rồi đi qua hàm kích hoạt tanh() (nếu là lớp ẩn).
// Layer: Đơn giản là một mảng Vec<Neuron> chạy song song trên cùng 1 vector đầu vào x.
// MLP: Nối tiếp nhiều Layer — đầu ra của lớp trước làm đầu vào cho lớp sau (ví dụ mạng 2 -> 4 -> 1: 2 đầu vào, 1 lớp ẩn 4 neuron, 1 đầu ra).
// Vòng lặp huấn luyện 5 bước kinh điển (giống hệt PyTorch):
// 1. zero_grad() (xóa đạo hàm cũ) $\rightarrow$ 2. forward() (dự đoán) $\rightarrow$ 3. loss (tính sai số MSE) $\rightarrow$ 4. backward() (lan truyền ngược tính grad) $\rightarrow$ 5. update ($w \leftarrow w - \text{lr} \cdot \text{grad}$).
// Bộ sinh số ngẫu nhiên tự viết (SimpleRng): Dùng thuật toán XorShift64 (10 dòng) để khởi tạo trọng số ngẫu nhiên trong khoảng [-1.0, 1.0] với hạt giống cố định (seed = 42), giúp kết quả chạy lần nào cũng ổn định và không cần cài crate rand.

use std::cell::RefCell;
use std::collections::HashSet;
use std::fmt;
use std::ops::{Add, Div, Mul, Neg, Sub};
use std::rc::Rc;

// =========================================================================
// PHẦN 1: LÕI AUTOGRAD (`Value`) - GIỮ NGUYÊN TỪ BƯỚC 1
// =========================================================================
struct ValueData {
    data: f64,
    grad: f64,
    op: &'static str,
    prev: Vec<Value>,
    backward_fn: Option<Box<dyn Fn()>>,
}

#[derive(Clone)]
pub struct Value(Rc<RefCell<ValueData>>);

impl Value {
    pub fn new(data: f64) -> Self {
        Self(Rc::new(RefCell::new(ValueData {
            data,
            grad: 0.0,
            op: "",
            prev: Vec::new(),
            backward_fn: None,
        })))
    }

    pub fn data(&self) -> f64 {
        self.0.borrow().data
    }

    pub fn grad(&self) -> f64 {
        self.0.borrow().grad
    }

    pub fn set_data(&self, val: f64) {
        self.0.borrow_mut().data = val;
    }

    pub fn zero_grad(&self) {
        self.0.borrow_mut().grad = 0.0;
    }

    fn id(&self) -> usize {
        Rc::as_ptr(&self.0) as usize
    }

    pub fn powf(&self, exp: f64) -> Value {
        let base = self.data();
        let out = Value(Rc::new(RefCell::new(ValueData {
            data: base.powf(exp),
            grad: 0.0,
            op: "pow",
            prev: vec![self.clone()],
            backward_fn: None,
        })));

        let self_clone = self.clone();
        let out_clone = out.clone();
        out.0.borrow_mut().backward_fn = Some(Box::new(move || {
            let out_grad = out_clone.grad();
            let local_grad = exp * self_clone.data().powf(exp - 1.0);
            self_clone.0.borrow_mut().grad += local_grad * out_grad;
        }));
        out
    }

    pub fn tanh(&self) -> Value {
        let t = self.data().tanh();
        let out = Value(Rc::new(RefCell::new(ValueData {
            data: t,
            grad: 0.0,
            op: "tanh",
            prev: vec![self.clone()],
            backward_fn: None,
        })));

        let self_clone = self.clone();
        let out_clone = out.clone();
        out.0.borrow_mut().backward_fn = Some(Box::new(move || {
            let out_grad = out_clone.grad();
            self_clone.0.borrow_mut().grad += (1.0 - t * t) * out_grad;
        }));
        out
    }

    pub fn backward(&self) {
        let mut topo: Vec<Value> = Vec::new();
        let mut visited: HashSet<usize> = HashSet::new();

        fn build_topo(v: &Value, visited: &mut HashSet<usize>, topo: &mut Vec<Value>) {
            if visited.insert(v.id()) {
                let children = v.0.borrow().prev.clone();
                for child in &children {
                    build_topo(child, visited, topo);
                }
                topo.push(v.clone());
            }
        }

        build_topo(self, &mut visited, &mut topo);

        self.0.borrow_mut().grad = 1.0;
        for node in topo.iter().rev() {
            let borrowed = node.0.borrow();
            if let Some(ref f) = borrowed.backward_fn {
                f();
            }
        }
    }
}

impl Add for &Value {
    type Output = Value;
    fn add(self, rhs: &Value) -> Value {
        let out = Value(Rc::new(RefCell::new(ValueData {
            data: self.data() + rhs.data(),
            grad: 0.0,
            op: "+",
            prev: vec![self.clone(), rhs.clone()],
            backward_fn: None,
        })));

        let lhs_c = self.clone();
        let rhs_c = rhs.clone();
        let out_c = out.clone();
        out.0.borrow_mut().backward_fn = Some(Box::new(move || {
            let g = out_c.grad();
            lhs_c.0.borrow_mut().grad += g;
            rhs_c.0.borrow_mut().grad += g;
        }));
        out
    }
}

impl Mul for &Value {
    type Output = Value;
    fn mul(self, rhs: &Value) -> Value {
        let out = Value(Rc::new(RefCell::new(ValueData {
            data: self.data() * rhs.data(),
            grad: 0.0,
            op: "*",
            prev: vec![self.clone(), rhs.clone()],
            backward_fn: None,
        })));

        let lhs_c = self.clone();
        let rhs_c = rhs.clone();
        let out_c = out.clone();
        out.0.borrow_mut().backward_fn = Some(Box::new(move || {
            let g = out_c.grad();
            let lhs_val = lhs_c.data();
            let rhs_val = rhs_c.data();
            lhs_c.0.borrow_mut().grad += rhs_val * g;
            rhs_c.0.borrow_mut().grad += lhs_val * g;
        }));
        out
    }
}

impl Neg for &Value {
    type Output = Value;
    fn neg(self) -> Value {
        self * &Value::new(-1.0)
    }
}

impl Sub for &Value {
    type Output = Value;
    fn sub(self, rhs: &Value) -> Value {
        self + &(-rhs)
    }
}

impl Div for &Value {
    type Output = Value;
    fn div(self, rhs: &Value) -> Value {
        self * &rhs.powf(-1.0)
    }
}

impl fmt::Debug for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let b = self.0.borrow();
        write!(
            f,
            "Value(data={:.4}, grad={:.4}, op='{}')",
            b.data, b.grad, b.op
        )
    }
}

// =========================================================================
// PHẦN 2: [M] BỘ SINH SỐ NGẪU NHIÊN NHỎ GỌN (XORSHIFT64 - KHÔNG CẦN CRATE RAND)
// =========================================================================
struct SimpleRng {
    state: u64,
}

impl SimpleRng {
    fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    // Sinh số nguyên 64-bit ngẫu nhiên bằng phép dịch bit XOR
    fn next_u64(&mut self) -> u64 {
        let mut x = self.state;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.state = x;
        x
    }

    // Chuyển số nguyên ngẫu nhiên sang số thực đều trong khoảng [-1.0, 1.0]
    // Dùng để khởi tạo trọng số ban đầu của Neuron (tránh tất cả trọng số = 0 gây đối xứng)
    fn next_f64_neg1_to_1(&mut self) -> f64 {
        let unit = (self.next_u64() as f64) / (u64::MAX as f64); // [0.0, 1.0]
        unit * 2.0 - 1.0 // [-1.0, 1.0]
    }
}

// =========================================================================
// PHẦN 3: [M] XÂY DỰNG MẠNG NƠ-RON: NEURON -> LAYER -> MLP
// =========================================================================

// --- 3.1. Một Neuron đơn lẻ ---
struct Neuron {
    // Danh sách trọng số w: mỗi đầu vào x_i sẽ nhân với 1 trọng số w_i tương ứng
    w: Vec<Value>,
    // Độ lệch (bias) b: giúp dịch chuyển ngưỡng kích hoạt của neuron
    b: Value,
    // Có đi qua hàm kích hoạt phi tuyến tanh() hay không?
    // (Lớp ẩn: true để học đường cong phi tuyến như XOR; Lớp đầu ra cuối: false để tự do xuất giá trị)
    nonlin: bool,
}

impl Neuron {
    fn new(nin: usize, nonlin: bool, rng: &mut SimpleRng) -> Self {
        let mut w = Vec::with_capacity(nin);
        for _ in 0..nin {
            w.push(Value::new(rng.next_f64_neg1_to_1()));
        }
        let b = Value::new(rng.next_f64_neg1_to_1());
        Self { w, b, nonlin }
    }

    // Lượt đi (Forward) của 1 Neuron: act = w[0]*x[0] + w[1]*x[1] + ... + b
    fn forward(&self, x: &[Value]) -> Value {
        // Bắt đầu tổng bằng bias `b`
        let mut act = self.b.clone();
        // Cộng dồn từng tích `w_i * x_i` (mỗi phép `*` và `+` đều tự động nối vào đồ thị Autograd!)
        for (wi, xi) in self.w.iter().zip(x.iter()) {
            let prod = wi * xi;
            act = &act + &prod;
        }
        if self.nonlin {
            act.tanh()
        } else {
            act
        }
    }

    // Gom toàn bộ tham số học được (w và b) của neuron này để Gradient Descent cập nhật
    fn parameters(&self) -> Vec<Value> {
        let mut params = self.w.clone();
        params.push(self.b.clone());
        params
    }
}

// --- 3.2. Một Lớp (Layer) gồm nhiều Neuron chạy song song ---
struct Layer {
    neurons: Vec<Neuron>,
}

impl Layer {
    // nin: số chiều đầu vào; nout: số neuron (cũng là số chiều đầu ra của lớp này)
    fn new(nin: usize, nout: usize, nonlin: bool, rng: &mut SimpleRng) -> Self {
        let mut neurons = Vec::with_capacity(nout);
        for _ in 0..nout {
            neurons.push(Neuron::new(nin, nonlin, rng));
        }
        Self { neurons }
    }

    // Cho toàn bộ các neuron trong lớp cùng tính trên đầu vào `x` -> trả về vector đầu ra
    fn forward(&self, x: &[Value]) -> Vec<Value> {
        self.neurons.iter().map(|n| n.forward(x)).collect()
    }

    fn parameters(&self) -> Vec<Value> {
        self.neurons.iter().flat_map(|n| n.parameters()).collect()
    }
}

// --- 3.3. Mạng Nơ-ron Nhiều Lớp (MLP - Multi-Layer Perceptron) ---
struct Mlp {
    layers: Vec<Layer>,
}

impl Mlp {
    // Ví dụ: Mlp::new(2, &[4, 1], rng) sẽ tạo:
    //   - Layer 0: 2 đầu vào -> 4 neuron (có tanh)
    //   - Layer 1: 4 đầu vào -> 1 neuron (tuyến tính, không tanh)
    fn new(nin: usize, nouts: &[usize], rng: &mut SimpleRng) -> Self {
        let mut sizes = Vec::with_capacity(nouts.len() + 1);
        sizes.push(nin);
        sizes.extend_from_slice(nouts);

        let mut layers = Vec::with_capacity(nouts.len());
        for i in 0..nouts.len() {
            let is_last_layer = i == nouts.len() - 1;
            layers.push(Layer::new(sizes[i], sizes[i + 1], !is_last_layer, rng));
        }
        Self { layers }
    }

    // Truyền dữ liệu lần lượt qua từng lớp từ đầu đến cuối
    fn forward(&self, x: &[Value]) -> Vec<Value> {
        let mut current = x.to_vec();
        for layer in &self.layers {
            current = layer.forward(&current);
        }
        current
    }

    // Lấy toàn bộ tham số (w, b) của cả mạng để zero_grad và cập nhật trọng số
    fn parameters(&self) -> Vec<Value> {
        self.layers.iter().flat_map(|l| l.parameters()).collect()
    }
}

// =========================================================================
// PHẦN 4: [M] HUẤN LUYỆN MẠNG MLP GIẢI BÀI TOÁN PHI TUYẾN XOR
// =========================================================================
fn main() {
    let mut rng = SimpleRng::new(42);

    // Tạo mạng MLP kiến trúc 2 -> 4 -> 1:
    // - 2 đầu vào (x1, x2)
    // - 1 lớp ẩn gồm 4 neuron (dùng tanh để bẻ cong không gian, tách được XOR)
    // - 1 đầu ra dự đoán nhãn (0.0 hoặc 1.0)
    let model = Mlp::new(2, &[4, 1], &mut rng);
    let params = model.parameters();

    // Bộ dữ liệu XOR kinh điển (không thể tách bằng 1 đường thẳng duy nhất):
    // (0, 0) -> 0
    // (0, 1) -> 1
    // (1, 0) -> 1
    // (1, 1) -> 0
    let dataset: [([f64; 2], f64); 4] = [
        ([0.0, 0.0], 0.0),
        ([0.0, 1.0], 1.0),
        ([1.0, 0.0], 1.0),
        ([1.0, 1.0], 0.0),
    ];

    let learning_rate = 0.08;
    let epochs = 300;

    println!("================ MICROGRAD-RS: TRAIN MLP ON XOR ================");
    println!("Kien truc mang : 2 -> 4 (tanh) -> 1 (linear)");
    println!("Tong so tham so: {} (w va b)", params.len());
    println!("Learning rate  : {learning_rate} | Epochs: {epochs}");
    println!("----------------------------------------------------------------");

    for epoch in 0..=epochs {
        // BƯỚC 1: XÓA ĐẠO HÀM CŨ (ZERO GRAD)
        // Bắt buộc phải đặt grad = 0 trước mỗi epoch, vì backward() dùng phép cộng dồn `+=`!
        for p in &params {
            p.zero_grad();
        }

        // BƯỚC 2 & 3: LƯỢT ĐI (FORWARD) & TÍNH HÀM MẤT MÁT (MSE LOSS)
        // Loss = trung bình của (y_pred - y_true)^2 trên cả 4 mẫu XOR
        let mut total_loss = Value::new(0.0);
        for (inputs, target) in &dataset {
            let x = vec![Value::new(inputs[0]), Value::new(inputs[1])];
            let pred = &model.forward(&x)[0];
            let y_true = Value::new(*target);

            // Sai số bình phương của 1 mẫu: (pred - y_true)^2
            let diff = pred - &y_true;
            let sq_err = diff.powf(2.0);
            total_loss = &total_loss + &sq_err;
        }
        // Chia cho 4 để lấy trung bình (Mean Squared Error)
        let mean_loss = &total_loss / &Value::new(dataset.len() as f64);

        // BƯỚC 4: LAN TRUYỀN NGƯỢC (BACKWARD)
        // Tự động tính d(mean_loss)/d(p) cho toàn bộ 17 tham số trong `params`
        mean_loss.backward();

        // BƯỚC 5: CẬP NHẬT TRỌNG SỐ (GRADIENT DESCENT)
        // Đi ngược chiều đạo hàm để làm giảm loss: p_moi = p_cu - lr * grad
        for p in &params {
            let updated = p.data() - learning_rate * p.grad();
            p.set_data(updated);
        }

        // In tiến độ hội tụ mỗi 50 epoch
        if epoch % 50 == 0 {
            println!("  Epoch {:>3} | MSE Loss = {:.6}", epoch, mean_loss.data());
        }
    }

    // Kiểm tra kết quả dự đoán sau khi huấn luyện xong
    println!("----------------------------------------------------------------");
    println!("KET QUA DU DOAN SAU HUAN LUYEN:");
    for (inputs, target) in &dataset {
        let x = vec![Value::new(inputs[0]), Value::new(inputs[1])];
        let pred = model.forward(&x)[0].data();
        let pred_class = if pred >= 0.5 { 1 } else { 0 };
        println!(
            "  Input [{:.0}, {:.0}] | Target = {:.0} | Pred = {:.4} -> Class = {}",
            inputs[0], inputs[1], target, pred, pred_class
        );
    }
    println!("================================================================");
}

// Chạy và kiểm chứng trên PowerShell
// cargo run

// Bạn sẽ thấy MSE Loss giảm dần từ khoảng ~0.5 xuống gần 0.000 sau 300 epoch và dự đoán đúng cả 4 trường hợp của bảng chân trị XOR ([0,0]->0, [0,1]->1, [1,0]->1, [1,1]->0).

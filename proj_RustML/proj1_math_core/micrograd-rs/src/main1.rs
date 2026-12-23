use std::cell::RefCell; // Cho phép sửa dữ liệu (grad/data) bên trong dù đang bị chia sẻ qua Rc
use std::collections::HashSet; // Lưu danh sách ID các nút đã duyệt khi chạy Topological Sort
use std::fmt;
use std::ops::{Add, Div, Mul, Neg, Sub}; // Các trait nạp chồng toán tử +, /, *, -, -x
use std::rc::Rc; // Con trỏ thông minh đếm tham chiếu: cho phép nhiều nút cùng trỏ tới 1 biến

// =========================================================================
// PHẦN 1: DỮ LIỆU BÊN TRONG MỖI NÚT CỦA ĐỒ THỊ TÍNH TOÁN
// =========================================================================
struct ValueData {
    // Giá trị số thực của nút (ví dụ: x1 = 2.0, hoặc kết quả x1 * w1 = -6.0)
    data: f64,

    // Đạo hàm của đầu ra cuối cùng theo nút này: d(Output) / d(this)
    // Khởi tạo = 0.0, sẽ được cập nhật khi gọi backward()
    grad: f64,

    // Tên phép toán tạo ra nút này ("+", "*", "tanh"...) -> chỉ để in debug cho dễ nhìn
    op: &'static str,

    // Danh sách các nút con (đầu vào) đã tạo ra nút này.
    // Ví dụ: nếu c = a + b thì prev của c là [a, b]. Nút lá (biến gốc) thì prev rỗng [].
    prev: Vec<Value>,

    // Hàm (closure) chứa công thức đạo hàm cục bộ (Chain Rule) cho riêng phép toán này.
    // - Option: vì nút lá (như x1, w1) không có phép toán nào tạo ra nó -> None.
    // - Box<dyn Fn()>: lưu một hàm ẩn danh (closure) có kích thước động trên Heap.
    backward_fn: Option<Box<dyn Fn()>>,
}

// =========================================================================
// PHẦN 2: KIỂU `Value` BỌC NGOÀI `Rc<RefCell<ValueData>>`
// =========================================================================
// #[derive(Clone)] ở đây RẤT NHẸ: khi gọi `.clone()` trên Value, Rust KHÔNG copy
// toàn bộ ValueData mà chỉ tăng bộ đếm tham chiếu của Rc lên +1 (cùng trỏ 1 ô nhớ).
#[derive(Clone)]
pub struct Value(Rc<RefCell<ValueData>>);

impl Value {
    // Tạo một nút lá mới (biến đầu vào hoặc trọng số w, b)
    pub fn new(data: f64) -> Self {
        Self(Rc::new(RefCell::new(ValueData {
            data,
            grad: 0.0,
            op: "",
            prev: Vec::new(),
            backward_fn: None,
        })))
    }

    // Đọc giá trị `data` hiện tại (.borrow() mượn chỉ đọc từ RefCell)
    pub fn data(&self) -> f64 {
        self.0.borrow().data
    }

    // Đọc giá trị đạo hàm `grad` hiện tại
    pub fn grad(&self) -> f64 {
        self.0.borrow().grad
    }

    // Cập nhật giá trị `data` (dùng khi cập nhật trọng số trong Gradient Descent ở Bước 2)
    pub fn set_data(&self, val: f64) {
        self.0.borrow_mut().data = val;
    }

    // Đặt lại grad = 0.0 trước mỗi vòng lặp huấn luyện mới (tránh cộng dồn grad từ vòng cũ)
    pub fn zero_grad(&self) {
        self.0.borrow_mut().grad = 0.0;
    }

    // Lấy địa chỉ bộ nhớ của vùng dữ liệu Rc làm ID duy nhất cho mỗi nút.
    // Hai biến `Value` là bản clone của nhau sẽ trả về CÙNG 1 địa chỉ -> giúp HashSet nhận ra đã duyệt rồi.
    fn id(&self) -> usize {
        Rc::as_ptr(&self.0) as usize
    }

    // =====================================================================
    // PHÉP LŨY THỪA: out = self ^ exp
    // Công thức đạo hàm: d(x^n)/dx = n * x^(n - 1)
    // Quy tắc dây chuyền: self.grad += (n * x^(n - 1)) * out.grad
    // =====================================================================
    pub fn powf(&self, exp: f64) -> Value {
        let base = self.data();

        // 1. Tính lượt đi (Forward): tạo nút kết quả `out` nhớ cha của nó là `self`
        let out = Value(Rc::new(RefCell::new(ValueData {
            data: base.powf(exp),
            grad: 0.0,
            op: "pow",
            prev: vec![self.clone()],
            backward_fn: None,
        })));

        // 2. Clone con trỏ Rc để đưa vào bên trong closure `move || { ... }`
        let self_clone = self.clone();
        let out_clone = out.clone();

        // 3. Gắn công thức đạo hàm ngược vào `out`
        out.0.borrow_mut().backward_fn = Some(Box::new(move || {
            // Đạo hàm truyền từ phía sau (từ đầu ra cuối cùng) tới nút `out`
            let out_grad = out_clone.grad();
            // Đạo hàm cục bộ của phép lũy thừa tại giá trị hiện tại của `self`
            let local_grad = exp * self_clone.data().powf(exp - 1.0);
            // PHẢI DÙNG `+=` (cộng dồn) chứ không dùng `=`, vì biến `self` có thể
            // tham gia vào nhiều nhánh khác nhau của đồ thị!
            self_clone.0.borrow_mut().grad += local_grad * out_grad;
        }));

        out
    }

    // =====================================================================
    // HÀM KÍCH HOẠT TANH: out = tanh(self)
    // Công thức đạo hàm: d(tanh(x))/dx = 1 - tanh(x)^2 = 1 - out^2
    // =====================================================================
    pub fn tanh(&self) -> Value {
        let t = self.data().tanh(); // Tính sẵn giá trị t = tanh(x)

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
            // Áp dụng Chain Rule: local_grad = (1 - t^2)
            self_clone.0.borrow_mut().grad += (1.0 - t * t) * out_grad;
        }));

        out
    }

    // =====================================================================
    // HÀM KÍCH HOẠT RELU: out = max(0, self)
    // Công thức đạo hàm: nếu self > 0 thì đạo hàm = 1, ngược lại = 0
    // =====================================================================
    pub fn relu(&self) -> Value {
        let val = self.data();

        let out = Value(Rc::new(RefCell::new(ValueData {
            data: if val > 0.0 { val } else { 0.0 },
            grad: 0.0,
            op: "relu",
            prev: vec![self.clone()],
            backward_fn: None,
        })));

        let self_clone = self.clone();
        let out_clone = out.clone();

        out.0.borrow_mut().backward_fn = Some(Box::new(move || {
            let out_grad = out_clone.grad();
            // Chỉ truyền đạo hàm ngược về nếu đầu vào > 0 (nếu <= 0 thì đạo hàm = 0)
            if self_clone.data() > 0.0 {
                self_clone.0.borrow_mut().grad += out_grad;
            }
        }));

        out
    }

    // =====================================================================
    // PHẦN 3: LAN TRUYỀN NGƯỢC TOÀN ĐỒ THỊ (BACKPROPAGATION)
    // =====================================================================
    pub fn backward(&self) {
        // `topo` sẽ chứa tất cả các nút theo thứ tự: nút con (đầu vào) đứng TRƯỚC nút cha (kết quả)
        let mut topo: Vec<Value> = Vec::new();
        let mut visited: HashSet<usize> = HashSet::new();

        // Hàm đệ quy DFS xây dựng thứ tự Topological Sort:
        // Đảm bảo khi duyệt ngược `topo.iter().rev()`, ta luôn tính xong `grad` của MỌI nút
        // phụ thuộc vào `x` trước khi chạy `x.backward_fn()`.
        fn build_topo(v: &Value, visited: &mut HashSet<usize>, topo: &mut Vec<Value>) {
            // `visited.insert(id)` trả về `true` nếu id này CHƯA từng được duyệt
            if visited.insert(v.id()) {
                // Clone danh sách `prev` ra ngoài để kết thúc lượt `.borrow()` ngay lập tức
                // (tránh lỗi RefCell panic nếu vừa borrow vừa borrow_mut)
                let children = v.0.borrow().prev.clone();
                for child in &children {
                    build_topo(child, visited, topo);
                }
                // Đẩy nút `v` vào sau khi toàn bộ các nút con của nó đã vào `topo`
                topo.push(v.clone());
            }
        }

        // Bắt đầu duyệt từ nút đầu ra cuối cùng (`self`)
        build_topo(self, &mut visited, &mut topo);

        // Bước khởi tạo: đạo hàm của đầu ra theo chính nó luôn bằng 1.0 (d(o)/d(o) = 1)
        self.0.borrow_mut().grad = 1.0;

        // Duyệt NGƯỢC danh sách `topo` (từ nút đầu ra cuối cùng về tận các nút lá)
        for node in topo.iter().rev() {
            let borrowed = node.0.borrow();
            if let Some(ref f) = borrowed.backward_fn {
                // Gọi closure tính đạo hàm cục bộ để cộng dồn `grad` vào các nút con trong `prev`
                f();
            }
        }
    }
}

// =========================================================================
// PHẦN 4: NẠP CHỒNG TOÁN TỬ (+, *, -, /) CHO `&Value`
// Lý do nạp chồng cho `&Value` (tham chiếu) thay vì `Value`:
// Để ta có thể viết `&a + &b` mà không làm mất quyền sở hữu (move) biến `a` và `b`,
// giúp dùng lại `a` và `b` nhiều lần trong các phép tính sau.
// =========================================================================

// PHÉP CỘNG: out = self + rhs
// Đạo hàm: d(a + b)/da = 1, d(a + b)/db = 1
// => Phép cộng đơn giản là "phân phối nguyên vẹn" out.grad về cả 2 nhánh!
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
            lhs_c.0.borrow_mut().grad += 1.0 * g;
            rhs_c.0.borrow_mut().grad += 1.0 * g;
        }));

        out
    }
}

// PHÉP NHÂN: out = self * rhs
// Đạo hàm: d(a * b)/da = b, d(a * b)/db = a
// => Đạo hàm của nhánh này bằng GIÁ TRỊ của nhánh kia nhân với out.grad!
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
            // Đọc sẵn data ra biến cục bộ TRƯỚC khi gọi `borrow_mut()`
            // RẤT QUAN TRỌNG: nếu biểu thức là `&a * &a` thì `lhs_c` và `rhs_c` trỏ CÙNG 1 ô nhớ!
            // Nếu vừa `borrow_mut()` lhs_c vừa gọi `rhs_c.data()` bên trong sẽ gây lỗi RefCell panic.
            let lhs_val = lhs_c.data();
            let rhs_val = rhs_c.data();

            lhs_c.0.borrow_mut().grad += rhs_val * g;
            rhs_c.0.borrow_mut().grad += lhs_val * g;
        }));

        out
    }
}

// PHÉP ĐỔI DẤU (-x): tái sử dụng phép nhân: -x = x * (-1.0)
impl Neg for &Value {
    type Output = Value;

    fn neg(self) -> Value {
        self * &Value::new(-1.0)
    }
}

// PHÉP TRỪ (a - b): tái sử dụng phép cộng & đổi dấu: a - b = a + (-b)
impl Sub for &Value {
    type Output = Value;

    fn sub(self, rhs: &Value) -> Value {
        self + &(-rhs)
    }
}

// PHÉP CHIA (a / b): tái sử dụng phép nhân & lũy thừa: a / b = a * (b ^ -1)
impl Div for &Value {
    type Output = Value;

    fn div(self, rhs: &Value) -> Value {
        self * &rhs.powf(-1.0)
    }
}

// In đẹp khi dùng `{:?}` để debug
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
// PHẦN 5: KIỂM CHỨNG ĐẠO HÀM TỰ ĐỘNG VỚI CÔNG THỨC GIẢI TÍCH
// =========================================================================
fn main() {
    // ---------------------------------------------------------------------
    // TEST 1: Mô phỏng 1 Neuron 2 đầu vào: o = tanh(x1*w1 + x2*w2 + b)
    // ---------------------------------------------------------------------
    let x1 = Value::new(2.0);
    let x2 = Value::new(0.0);
    let w1 = Value::new(-3.0);
    let w2 = Value::new(1.0);
    // Chọn b = 6.881373587... sao cho n = 2*(-3) + 0*(1) + b = 0.881373587
    // => tanh(n) = sqrt(2)/2 ≈ 0.707107  =>  1 - tanh(n)^2 = 0.5 (số rất đẹp để nhẩm tay!)
    let b = Value::new(6.8813735870195432);

    // Lượt đi (Forward pass): tự động xây dựng đồ thị tính toán
    let x1w1 = &x1 * &w1; // -6.0
    let x2w2 = &x2 * &w2; //  0.0
    let n = &(&x1w1 + &x2w2) + &b; // 0.881373587
    let o = n.tanh(); // 0.707107

    // Lượt về (Backward pass): tự động tính đạo hàm cho TẤT CẢ các nút
    o.backward();

    // Kiểm tra bằng nhẩm tay:
    //   do/dn  = 1 - o^2 = 0.5
    //   do/db  = do/dn * 1  = 0.5
    //   do/dw1 = do/dn * x1 = 0.5 * 2.0  =  1.0
    //   do/dx1 = do/dn * w1 = 0.5 * -3.0 = -1.5
    //   do/dw2 = do/dn * x2 = 0.5 * 0.0  =  0.0
    //   do/dx2 = do/dn * w2 = 0.5 * 1.0  =  0.5
    println!("================ MICROGRAD-RS (STEP 1) ================");
    println!("Output o = {:.6} (ky vong ~0.707107)", o.data());
    println!("  dx1 = {:.4} (ky vong -1.5000)", x1.grad());
    println!("  dw1 = {:.4} (ky vong  1.0000)", w1.grad());
    println!("  dx2 = {:.4} (ky vong  0.5000)", x2.grad());
    println!("  dw2 = {:.4} (ky vong  0.0000)", w2.grad());
    println!("  db  = {:.4} (ky vong  0.5000)", b.grad());

    // ---------------------------------------------------------------------
    // TEST 2: Kiểm tra lỗi kinh điển khi 1 biến xuất hiện nhiều lần
    // f(a) = (a * a) + (a + a) = a^2 + 2a
    // Đạo hàm giải tích: f'(a) = 2a + 2  => tại a = 3, f'(3) = 8.0
    // Nếu ở trên ta quên dùng `+=` mà dùng `=` thì kết quả sẽ bị ghi đè sai ngay!
    // ---------------------------------------------------------------------
    let a = Value::new(3.0);
    let f = &(&a * &a) + &(&a + &a);
    f.backward();

    println!("-------------------------------------------------------");
    println!(
        "Reuse-node test: f(3) = {:.1}, f'(3) = {:.1} (ky vong 8.0)",
        f.data(),
        a.grad()
    );
    println!("=======================================================");
}

// 4. Chạy và kiểm chứng trên PowerShell
// cargo run

// Chạy lên xanh khớp đúng đạo hàm (dw1 = 1.0000, dx1 = -1.5000, f'(3) = 8.0) báo mình

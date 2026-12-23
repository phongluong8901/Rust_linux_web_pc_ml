Bắt đầu Nhánh Rust ML — Nhóm 1 (Đại số Tuyến tính, Tensor & Autograd) với Project 1: micrograd-rs (thuần Rust, 0 crate ngoài) — tự viết động cơ đạo hàm tự động Reverse-mode Autograd xây dựng đồ thị tính toán động (dynamic computation graph):

Cấu trúc lõi Value: Bọc Rc<RefCell<ValueData>> để nhiều nút có thể chia sẻ chung một biến đầu vào và cập nhật đạo hàm (grad) tại chỗ.
Các phép toán vi phân: Cộng (+), Nhân (*), Trừ (-), Chia (/), Lũy thừa (powf), và hàm kích hoạt phi tuyến tanh(), relu().
Lan truyền ngược (backward()): Tự động sắp xếp topo (Topological Sort) đồ thị tính toán từ nút kết quả về các nút lá và áp dụng quy tắc dây chuyền (Chain Rule) tích lũy grad.

Lộ trình 2 bước cho micrograd-rs:

Bước 1: Dựng lõi Autograd Engine (Value) hỗ trợ nạp chồng toán tử (Add, Mul, Sub, Div), tanh/relu, backward() và kiểm chứng đạo hàm bằng công thức giải tích.
Bước 2: Xây dựng Neuron, Layer, MLP trên lõi Value và huấn luyện giải bài toán phân loại phi tuyến XOR bằng vòng lặp Gradient Descent.
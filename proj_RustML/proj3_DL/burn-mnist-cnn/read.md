Bắt đầu Nhóm 3 (Khung Học sâu Thuần Rust — Deep Learning Frameworks) với Project 1: burn-mnist-cnn (burn) — xây dựng mạng nơ-ron tích chập (CNN) nhận diện ảnh chữ số viết tay chuẩn MNIST (28 × 28, 10 lớp 0..9) bằng framework Burn.

Trước khi đọc code, bạn chỉ cần nắm 3 tư duy cốt lõi làm nên sức mạnh của Burn:

Tách biệt hoàn toàn Kiến trúc Mạng và Phần cứng (B: Backend):
Toàn bộ mạng CNN được viết với kiểu tổng quát Model<B: Backend>. Nhờ vậy, khi muốn chuyển từ chạy trên CPU (NdArray) sang chạy trên GPU (Wgpu — Vulkan/DX12/Metal), bạn không cần sửa 1 dòng code nào của mô hình, chỉ cần đổi đúng 1 dòng type MyBackend = ...; ở main.rs.
Macro #[derive(Module)]:
Gắn #[derive(Module)] lên struct MnistCnn<B: Backend> sẽ tự động sinh code quản lý toàn bộ trọng số (Conv2d, Linear), hỗ trợ lưu/nạp checkpoint và tự động thu thập gradient khi huấn luyện.
Bọc Autodiff<B> để bật Lan truyền ngược (Backpropagation):
Bản thân NdArray hay Wgpu chỉ tính toán lượt đi (Forward). Khi bọc nó thành Autodiff<NdArray>, Burn tự động ghi lại đồ thị tính toán (giống hệt cơ chế bạn đã tự viết ở micrograd-rs!) để gọi .backward() tính đạo hàm cho toàn bộ mạng.

Lộ trình 2 bước cho burn-mnist-cnn:

Bước 1: Dựng hoàn chỉnh kiến trúc mạng CNN (Conv2d -> ReLU -> MaxPool2d -> Linear) bằng B: Backend, chạy thử lượt đi (Forward), tính CrossEntropyLoss và chạy .backward() kiểm tra luồng gradient trên Autodiff<NdArray>.
Bước 2: Bổ sung vòng lặp huấn luyện hoàn chỉnh (Adam Optimizer, chia Mini-Batch, đánh giá Accuracy) và bật cờ chuyển đổi GPU Backend (wgpu) qua Cargo feature.
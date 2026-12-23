Sang Project 2 của Nhóm 3 (Deep Learning Frameworks): candle-resnet-finetune (candle-core + candle-nn) — dùng framework Candle (của Hugging Face) để xây dựng mạng ResNet thu nhỏ, lưu/nạp trọng số chuẩn safetensors, và thực hiện Fine-tuning (Transfer Learning) cho bài toán phân loại ảnh tùy chỉnh.

Trước khi đọc code, bạn chỉ cần nắm 3 cơ chế cốt lõi của Candle (rất giống PyTorch nhưng an toàn kiểu dữ liệu của Rust):

VarMap và VarBuilder (Quản lý trọng số theo tên):
Trong Candle, mọi trọng số học được (weight, bias) đều được lưu trong một bảng băm VarMap theo tên dạng đường dẫn (vd: "block1.conv1.weight", "head.bias").
VarBuilder đóng vai trò "người phát trọng số": khi bạn gọi vb.pp("block1") (push prefix), nó tự động ghép tên "block1.conv1.weight". Nhờ có tên chuẩn như vậy, Candle có thể lưu thẳng toàn bộ VarMap ra file .safetensors và nạp lại chính xác từng lớp.
Đường tắt Skip Connection của ResNet (out = ReLU(F(x) + x)):
Mạng CNN càng sâu càng dễ bị mất đạo hàm (vanishing gradient). ResNet giải quyết bằng cách cộng thẳng đầu vào x vào đầu ra của 2 lớp tích chập F(x). Đạo hàm nhờ đó có thể "chạy đường cao tốc" thẳng qua phép cộng + x về các lớp đầu.
Global Average Pooling (GAP):
Thay vì duỗi phẳng (flatten) ra hàng nghìn nút như CNN cổ điển, ResNet tính trung bình cộng trên toàn bộ chiều cao H và chiều rộng W của từng kênh đặc trưng ([B, C, H, W] -> [B, C]), giúp giảm mạnh số tham số và nhận được ảnh kích thước linh hoạt.

Lộ trình 2 bước cho candle-resnet-finetune:

Bước 1: Xây dựng Mini-ResNet (gồm ResidualBlock + GlobalAvgPool + Linear), kiểm chứng lượt đi (Forward), xuất toàn bộ trọng số ra tệp resnet_pretrained.safetensors rồi nạp lại vào một mô hình mới để xác nhận kết quả khớp 100%.
Bước 2: Thực hiện Fine-tuning (Transfer Learning) — nạp trọng số phần Backbone từ resnet_pretrained.safetensors, đóng băng (freeze) toàn bộ Backbone, gắn Classifier Head mới (3 lớp tùy chỉnh) và chỉ huấn luyện lớp Head bằng AdamW.
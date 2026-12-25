Bắt đầu Nhóm 12 (Triển khai Mô hình & MLOps — Model Serving & Production) với Project 1: dynamic-batch-server (axum + ort + tokio) — API suy luận hỗ trợ Dynamic Batching, gom các request đến gần nhau trong cửa sổ 10–20 ms thành 1 tensor batch duy nhất để tối đa hóa thông lượng (throughput) và tận dụng tốt hơn SIMD/GPU.

Trước khi đọc code, bạn chỉ cần nắm 3 ý cốt lõi của Dynamic Batching:

Cửa sổ gom lô (batch_window_ms + max_batch_size):
Các handler axum không gọi thẳng Session::run() từng request một; chúng gửi (features, oneshot::Sender) vào kênh mpsc cho một Batcher Worker chuyên trách.
Worker đợi request đầu tiên, sau đó gom thêm trong tối đa 15 ms (hoặc xả ngay khi đủ max_batch_size, vd 32), chạy 1 lần suy luận batch, rồi trả kết quả đúng về từng oneshot tương ứng.
Padding & Attention/Batch Mask:
Với dữ liệu dạng bảng/embedding cố định chiều D, ghép thành tensor [B, D] rất gọn; với chuỗi có độ dài khác nhau, cần pad về max_len trong batch và giữ batch_sizes để cắt lại đúng kết quả cho từng client.
Chế độ kép (ONNX thật + Fallback):
Nếu có model.onnx, chạy suy luận qua ort; nếu chưa có file, dùng phép nhân ma trận batch mô phỏng để bạn test tải đồng thời ngay trên máy.
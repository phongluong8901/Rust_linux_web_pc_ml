- Nhóm 10: Lượng tử hóa & Nén Mô hình Sâu (Quantization & Pruning)
Thu nhỏ kích thước mô hình gấp 4–8 lần mà vẫn giữ độ chính xác để chạy mượt trên PC/Edge.
qat-fake-quantizer (burn): Cài đặt Quantization-Aware Training (QAT) dùng bộ ước lượng Straight-Through Estimator (STE) để mô hình tự thích nghi với sai số INT8 ngay lúc học.
awq-gptq-calibrator (candle / ndarray): Hiện thực thuật toán lượng tử hóa 4-bit nhận biết kích hoạt (mô phỏng AWQ/GPTQ) dựa trên tập dữ liệu hiệu chuẩn nhỏ.
magnitude-pruning-sparse (thuần Rust): Tỉa thưa trọng số có độ lớn nhỏ (Unstructured & Structured Channel Pruning) và lưu trữ dưới dạng ma trận thưa CSR để tăng tốc suy luận.
Bước 2: Code hoàn chỉnh (src/main.rs)
Dự án này sẽ chứng minh trực quan 3 điều cốt lõi của Mixed Precision Training (cơ chế torch.cuda.amp.GradScaler dùng trong thực tế):

FP16 thuần (không Scaler): Gradient nhỏ bị underflow thành 0.0 khiến trọng số đứng im không học được.

FP16 + Dynamic GradScaler: Nhân phóng đại Loss để cứu gradient khỏi underflow, giữ Master Weights ở FP32, tự động hạ scale khi gặp tràn số (Inf/NaN) và tăng scale trở lại khi ổn định.

BF16: Có dải số mũ (exponent) giống hệt FP32 nên không bị underflow và không cần Loss Scaling.
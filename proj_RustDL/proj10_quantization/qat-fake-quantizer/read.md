Bước 2: Code hoàn chỉnh (src/main.rs)
Dự án này hiện thực trọn vẹn Quantization-Aware Training (QAT) với Straight-Through Estimator (STE) trong 1 file duy nhất:

fake_quantize_ste: Lượng tử hóa đối xứng (Symmetric Quantization) cho cả trọng số và kích hoạt ngay trong lúc forward, dùng mẹo x + (x_q - x).detach() để vượt qua đạo hàm bằng 0 của hàm round().

QatLinear: Bọc lớp Linear của Burn để chạy giả lập sai số INT8 ở mọi bước huấn luyện, giúp mạng tự dịch chuyển trọng số vào vùng "chịu nhiễu lượng tử hóa tốt".

Kiểm chứng thực chiến (FP32 vs QAT vs Pure INT8 Inference):

Nén toàn bộ trọng số QAT sang mảng Vec<i8> thật (giảm đúng 4 lần bộ nhớ so với f32).

Chạy suy luận thuần số nguyên (i8 * i8 -> i32 tích lũy rồi mới dequantize) và đối chiếu độ chính xác với bản FP32.
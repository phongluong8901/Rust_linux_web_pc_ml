Bước 2: Code hoàn chỉnh (src/main.rs)
Dự án này chạy thí nghiệm đối chứng đầy đủ trong 1 file duy nhất:

Train Teacher (mạng lớn 8 -> 128 -> 128 -> 4): Học bài toán phân loại phi tuyến 4 lớp bằng Cross-Entropy chuẩn.

Train Student Baseline (mạng siêu nhỏ 8 -> 12 -> 4, ít hơn ~100x tham số): Chỉ học trực tiếp từ nhãn cứng (hard labels).

Train Student Distilled (cùng kiến trúc siêu nhỏ): Học kết hợp giữa nhãn mềm (soft logits) từ Teacher với nhiệt độ T = 4.0 (KL Divergence) và nhãn cứng, rồi so sánh độ chính xác trên tập kiểm thử (validation).
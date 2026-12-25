Sang Project 2 của Nhóm 12 (Triển khai Mô hình & MLOps): grpc-inference-worker (tonic + ort) — dịch vụ suy luận qua gRPC (tương tự NVIDIA Triton thu nhỏ) hỗ trợ nạp nóng (hot-reload) nhiều phiên bản mô hình và định tuyến A/B Testing an toàn qua ArcSwap / RwLock.

Trước khi đọc code, bạn chỉ cần nắm 3 ý cốt lõi của Model Worker kiểu Triton:

Registry đa phiên bản (ModelRegistry):
Lưu các phiên bản (v1, v2, ...) dưới dạng Arc<ModelVersion> để khi nạp nóng phiên bản mới, các request đang chạy vẫn hoàn tất trên bản cũ mà không bị khóa mutex chặn luồng.
A/B Routing có kiểm soát:
Chia lưu lượng theo tỷ lệ traffic_split_v2 (ví dụ 0.2 = 20% sang v2, 80% sang v1) hoặc ép cố định qua version khi client muốn kiểm thử trực tiếp.
Nạp nóng không gián đoạn (ReloadModel):
Cập nhật bảng phiên bản + tỷ lệ chia traffic ngay trong runtime, kèm thống kê số lượt gọi theo từng phiên bản để đối chiếu độ trễ và phân phối.
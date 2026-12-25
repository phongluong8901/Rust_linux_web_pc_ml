Sang Project 3 (project cuối cùng của Nhóm 10 — Học Tăng cường & Điều khiển): onnx-policy-controller (ort + tokio) — xây dựng vòng lặp điều khiển thời gian thực tần số cao (50–200 Hz), nạp policy đã huấn luyện (.onnx), nhận trạng thái cảm biến, kẹp an toàn (safety clamp + rate limit) và xuất lệnh hành động với độ trễ cực thấp.

Trước khi đọc code, bạn chỉ cần nắm 3 ý cốt lõi của bộ điều khiển RL thời gian thực:

Chu kỳ cố định không trôi pha (tokio::time::interval):
Ở 100 Hz (10 ms/tick) hoặc 200 Hz (5 ms/tick), dùng MissedTickBehavior::Burst hoặc Delay có giám sát jitter để phát hiện ngay khi suy luận vượt ngân sách thời gian.
Tầng bảo vệ an toàn trước khi xuất lệnh (Safety Shield):
Policy RL có thể xuất giá trị ngoại lai khi cảm biến nhiễu: cần NaN/Inf guard, clamp biên độ ([-max_cmd, +max_cmd]), và giới hạn tốc độ thay đổi (max_delta_per_tick) để tránh giật cơ cấu chấp hành.
Chế độ kép (ONNX thật + Fallback tuyến tính):
Nếu có file policy.onnx, nạp qua ort (Session + TensorRef); nếu chưa có file, dùng ma trận phản hồi PD/LQR dự phòng để kiểm chứng trọn vẹn jitter, P99 latency và thống kê an toàn.
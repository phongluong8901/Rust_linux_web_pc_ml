Bước 2: Code hoàn chỉnh (src/main.rs)
Dự án này hiện thực trọn vẹn thuật toán DPO (Rafailov et al., 2023) — kỹ thuật thay thế RLHF/PPO mà không cần huấn luyện mạng Reward riêng:

Hai bản sao mô hình: policy (được cập nhật bằng AdamW) và ref_model (sao chép đúng trọng số khởi tạo từ policy nhưng đóng băng hoàn toàn làm mốc tham chiếu KL).

Tính tổng Log-Probability của chuỗi trả lời: Gom đúng xác suất log của từng token mục tiêu bằng log_softmax + gather.

Hàm mất mát DPO & Implicit Reward:

Tại Step 0 (khi policy == ref_model), reward_margin = 0.0 và dpo_loss = ln(2) ≈ 0.6931.

Sau khi train, xác suất của chuỗi chosen tăng vọt, chuỗi rejected bị đẩy xuống, và reward_margin tăng dương rõ rệt.
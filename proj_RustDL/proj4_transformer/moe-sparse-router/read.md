Bước 2: Code hoàn chỉnh (src/main.rs)
Dự án này hiện thực trọn vẹn lớp Sparse MoE chuẩn kiến trúc Mixtral / DeepSeek-MoE:

Router (Gating Network): Chiếu từng token sang xác suất phân bổ cho E chuyên gia (experts), chọn ra Top-K chuyên gia có điểm cao nhất và chuẩn hóa lại trọng số Top-K để tổng bằng 1.0.

Sparse Token Dispatch (index_select & index_add): Chỉ gom đúng những token được định tuyến vào chuyên gia e để tính toán (không tính thừa cho các chuyên gia không được chọn), rồi cộng dồn kết quả về đúng vị trí token ban đầu.

Load Balancing Loss (Auxiliary Loss): Ngăn chặn hiện tượng Expert Collapse (mạng chỉ dồn hết token vào 1-2 chuyên gia quen thuộc, bỏ đói các chuyên gia còn lại).

Thí nghiệm: Train lớp MoE (4 experts, Top-2) bằng AdamW, in ra tỉ lệ tải (load) của từng chuyên gia và thấy cả task_loss lẫn aux_loss đều hội tụ đẹp.
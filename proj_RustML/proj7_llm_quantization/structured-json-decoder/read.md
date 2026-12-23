Sang Project 3 (project cuối cùng của Nhóm 7 — Local LLM & Quantization): structured-json-decoder (candle-core + serde_json) — ép LLM cục bộ sinh đầu ra tuân thủ tuyệt đối JSON Schema bằng kỹ thuật Grammar-Constrained Decoding (chính là cơ chế lõi đứng sau Outlines, llama.cpp grammar, và Structured Outputs của các API lớn).

Trước khi đọc code, bạn chỉ cần nắm 3 ý cốt lõi của Grammar-Constrained Decoding:

Máy trạng thái hữu hạn (FSM — Finite State Machine):
Thay vì sinh tự do rồi mới kiểm tra JSON (dễ lỗi cú pháp, thừa dấu phẩy, thiếu ngoặc }), ta biểu diễn JSON Schema thành một chuỗi trạng thái hợp lệ (vd: Start $\rightarrow$ {"name":" $\rightarrow$ [chữ cái] $\rightarrow$ ","age": $\rightarrow$ [chữ số] $\rightarrow$ } $\rightarrow$ Done).
Che Logit (Logit Masking với $-\infty$):
Ở mỗi bước sinh token, trước khi chạy Softmax, ta hỏi FSM: "Ở trạng thái hiện tại, những token ID nào trong từ điển được phép xuất hiện?".
Toàn bộ các token không hợp lệ bị gán logit bằng f32::NEG_INFINITY ($-\infty$). Sau khi qua Softmax, xác suất của chúng bằng đúng 0.0 — LLM không có cơ hội chọn sai cú pháp, ngay cả khi Temperature cao hay mô hình nhỏ bị "ảo giác".
Đảm bảo 100% hợp lệ ngay từ bước sinh:
Kết quả thu được luôn parse thành công qua serde_json::from_str::<T>() ngay lần đầu, không cần vòng lặp retry tốn token.

Lộ trình 2 bước cho structured-json-decoder:

Bước 1: Tự cài đặt JSON Schema FSM + Logit Masker (mask_logits) trên candle-core, cho chạy thử với logits ngẫu nhiên 100% (tình huống khắc nghiệt nhất) để kiểm chứng đầu ra vẫn parse thành công 100% vào struct Rust bằng serde_json.
Bước 2: Nâng cấp thành Schema Builder tổng quát (hỗ trợ tự định nghĩa các trường String, Int, Bool, Enum) và ghép vào vòng lặp giải mã Autoregressive + KV-Cache để xuất JSON streaming theo thời gian thực.
Bước 2: Code hoàn chỉnh (src/main.rs)
Dự án này mô phỏng đúng LLaVA Stage 1 (Feature Alignment):

Đóng băng cả Vision Encoder lẫn LLM: Cả hai được khởi tạo trong frozen_varmap (không đưa vào AdamW), giữ nguyên trọng số 100%.

Chỉ huấn luyện cầu nối MlpProjector: Kiến trúc 2 lớp Linear(vision_dim -> llm_dim) -> GELU -> Linear(llm_dim -> llm_dim) (nằm riêng trong proj_varmap).

Ghép chuỗi đa phương thức (Multimodal Sequence Fusion):

Nối [Visual Tokens đã chiếu: B, N_v, llm_dim] + [Text Prompt Embeddings: B, N_t, llm_dim] thành 1 chuỗi duy nhất [B, N_v + N_t, llm_dim] rồi đưa thẳng vào tầng Transformer của LLM.

Hỏi đáp trực tiếp trên ảnh (Visual QA): Đưa 3 loại ảnh khác nhau + cùng 1 câu hỏi "what is this ?" -> chỉ nhờ cập nhật cầu nối Projector, LLM đóng băng học được cách "nhìn" ảnh và trả lời đúng nhãn ("red_circle", "blue_square", "green_triangle").
Sang Project 3 (project cuối cùng của Nhóm 3 — Deep Learning Frameworks): custom-optimizer-lab (candle-core) — tự cài đặt từ con số 0 các bộ tối ưu hóa hiện đại (SGD + Momentum, RMSProp, AdamW) và Cosine Annealing LR Scheduler, sau đó cho chúng đua tốc độ hội tụ trên hàm Rosenbrock (thung lũng hình quả chuối — bài test kinh điển để thử sức mọi thuật toán tối ưu hóa).

Trước khi đọc code, bạn chỉ cần nắm 3 ý cốt lõi phân biệt các bộ tối ưu này:

Tại sao SGD thuần dễ bị "lạc đường"?
Hàm Rosenbrock $f(x, y) = (1 - x)^2 + 100(y - x^2)^2$ có một thung lũng rất hẹp và cong dẫn về cực tiểu toàn cục $(x=1, y=1)$ nơi $f(1,1) = 0$.
SGD + Momentum cộng thêm "quán tính" $v_t = \beta v_{t-1} + g_t$ để vượt qua các đoạn dốc nhỏ, nhưng vẫn dùng cùng 1 bước nhảy (lr) cho mọi chiều nên dễ bị dao động qua lại 2 bên thành thung lũng.
RMSProp (Bước nhảy thích nghi theo từng tham số):
Giữ trung bình trượt bình phương đạo hàm $s_t = \rho s_{t-1} + (1 - \rho) g_t^2$, rồi chia đạo hàm cho $\sqrt{s_t} + \epsilon$. Chiều nào dốc đứng ($g_t$ lớn) sẽ tự động giảm bước nhảy, chiều nào phẳng ($g_t$ nhỏ) sẽ tự động tăng bước nhảy.
AdamW (Kết hợp Momentum + RMSProp + Decoupled Weight Decay):
Kết hợp cả moment bậc 1 ($m_t$ — quán tính giống Momentum) lẫn moment bậc 2 ($v_t$ — thích nghi bước nhảy giống RMSProp), kèm hiệu chỉnh sai lệch ban đầu (bias correction $\hat{m}_t, \hat{v}_t$) và tách riêng hệ số suy giảm trọng số Weight Decay ($\theta \leftarrow \theta - \text{lr} \cdot \lambda \cdot \theta$). Đây là bộ tối ưu mặc định để huấn luyện hầu hết các LLM (GPT, LLaMA, Qwen) hiện nay.

Lộ trình 2 bước cho custom-optimizer-lab:

Bước 1: Tự cài đặt trait CustomOptimizer cùng 3 bộ tối ưu SGD-Momentum, RMSProp, và AdamW trên candle-core, rồi cho đua hội tụ trên hàm Rosenbrock 2D.
Bước 2: Bổ sung Cosine Annealing LR Scheduler (kèm Warmup), vẽ biểu đồ hội tụ Loss trực tiếp trên Terminal và xuất dữ liệu ra loss_curves.csv.
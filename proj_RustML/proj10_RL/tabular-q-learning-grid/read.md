Bắt đầu Nhóm 10 (Học Tăng cường & Điều khiển — Reinforcement Learning) với Project 1: tabular-q-learning-grid (thuần Rust) — cài đặt môi trường GridWorld / FrozenLake và so sánh Q-Learning (off-policy) với SARSA (on-policy), trực quan hóa quá trình hội tụ chính sách (V(s) và mũi tên π(s)) ngay trên terminal.

Trước khi đọc code, bạn chỉ cần nắm 3 ý cốt lõi của Tabular RL:

Q-Learning (Off-policy — Bellman optimality):
$$Q(s, a) \leftarrow Q(s, a) + \alpha \Bigl[ r + \gamma \max_{a'} Q(s', a') - Q(s, a) \Bigr]$$
Cập nhật theo hành động tối ưu nhất có thể ở trạng thái kế tiếp, nên thường học đường đi sát mép hố (H) nhanh hơn khi đánh giá tham lam.
SARSA (On-policy — State–Action–Reward–State–Action):
$$Q(s, a) \leftarrow Q(s, a) + \alpha \Bigl[ r + \gamma Q(s', a') - Q(s, a) \Bigr]$$
Cập nhật theo đúng hành động $a'$ mà chính sách $\varepsilon$-greedy thực sự chọn ở $s'$, nên có xu hướng né hố an toàn hơn trong lúc huấn luyện.
Epsilon-greedy & Decay:
Khám phá ngẫu nhiên với xác suất $\varepsilon$ lúc đầu, giảm dần về $\varepsilon_{\min}$ để khai thác bảng $Q$ đã hội tụ.
Sang Project 2 của Nhóm 10 (Học Tăng cường & Điều khiển): ppo-cartpole-burn (burn) — tự cài đặt thuật toán PPO (Proximal Policy Optimization) với mạng Actor-Critic để giải bài toán cân bằng con lắc ngược (CartPole-v1) hoàn toàn bằng Rust, không cần Python.

Trước khi đọc code, bạn chỉ cần nắm 3 ý cốt lõi của PPO:

Actor-Critic 2 đầu ra:
Actor ($\pi_\theta(a\vert{}s)$): Nhận trạng thái 4 chiều [x, x_dot, theta, theta_dot] và trả về xác suất 2 hành động (đẩy trái / đẩy phải).
Critic ($V_\phi(s)$): Ước lượng tổng phần thưởng kỳ vọng từ trạng thái hiện tại để làm baseline giảm phương sai.
GAE (Generalized Advantage Estimation):
Tính lợi thế $A_t$ mượt mà qua $\gamma$ (chiết khấu 0.99) và $\lambda$ (bias-variance 0.95):
$$\delta_t = r_t + \gamma V(s_{t+1}) - V(s_t), \qquad A_t = \delta_t + \gamma \lambda A_{t+1}$$
Clipped Surrogate Objective (trái tim của PPO):
Giới hạn tỷ lệ cập nhật chính sách $r_t(\theta) = \frac{\pi_\theta(a_t\vert{}s_t)}{\pi_{\theta_{\text{old}}}(a_t\vert{}s_t)}$ trong khoảng $[1 - \epsilon, 1 + \epsilon]$ (với $\epsilon = 0.2$) để policy không bao giờ bị "sập" sau một bước gradient quá lớn.
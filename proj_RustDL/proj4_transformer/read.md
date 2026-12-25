- Nhóm 4: Kiến trúc Transformer từ Con số 0 (Transformer Internals)
Tự tay viết từng thành phần bên trong các mô hình ngôn ngữ lớn hiện đại.
multihead-rope-attention (candle / burn): Tự cài đặt Scaled Dot-Product Attention, Causal Mask, RoPE (Rotary Positional Embedding) và GQA (Grouped-Query Attention).
gpt-pretrain-mini (burn): Huấn luyện từ đầu một mô hình GPT mini (vài triệu tham số) trên tập văn bản thuần (như truyện/mã nguồn Rust) để quan sát quá trình sinh chữ từ ngẫu nhiên đến có nghĩa.
moe-sparse-router (candle): Hiện thực lớp Mixture of Experts (MoE) với mạng Gating Top-K, Load Balancing Loss và định tuyến token vào các chuyên gia con.
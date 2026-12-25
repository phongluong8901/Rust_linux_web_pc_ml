- Nhóm 3: Mạng Chuỗi & Kiến trúc Không gian Trạng thái (RNN, LSTM & SSM/Mamba)
Xử lý dữ liệu tuần tự dài và tìm hiểu thế hệ kiến trúc cạnh tranh trực tiếp với Transformer.
lstm-gru-seq2seq (burn): Tự cài đặt các cổng (Forget, Input, Output Gate) của LSTM/GRU cho bài toán dự báo chuỗi thời gian hoặc dịch máy mini.
mini-mamba-ssm (candle): Hiện thực khối Selective State Space Model (S6 / Mamba) thuần Rust với độ phức tạp tuyến tính $O(N)$ theo độ dài chuỗi.
rwkv-linear-attention (candle): Xây dựng lớp Time-Mixing và Channel-Mixing của kiến trúc RWKV — huấn luyện song song như Transformer nhưng suy luận như RNN tốn $O(1)$ bộ nhớ.
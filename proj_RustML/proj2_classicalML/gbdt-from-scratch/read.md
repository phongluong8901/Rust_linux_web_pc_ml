Sang Project 2 của Nhóm 2 (Học máy Cổ điển): gbdt-from-scratch (rayon) — tự cài đặt Cây quyết định hồi quy (CART Decision Tree) và Gradient Boosted Trees (XGBoost thu nhỏ) chạy song song đa luồng.

Trước khi đọc code, bạn chỉ cần nắm 3 ý cốt lõi của thuật toán cây quyết định (nền tảng của cả Random Forest lẫn XGBoost):

Tại sao GBDT luôn dùng Cây Hồi quy (Regression Tree)?
Trong GBDT, mỗi cây mới không dự đoán trực tiếp nhãn gốc mà dự đoán phần sai số còn sót lại (residual / negative gradient) của các cây trước đó. Vì sai số là số thực liên tục, mọi cây con đều là Cây Hồi quy.
Mẹo toán học giúp tìm điểm cắt tối ưu cực nhanh ($O(N \log N)$ thay vì $O(N^2)$):
Để cắt một nút thành nhánh Trái ($x_f \le t$) và nhánh Phải ($x_f > t$), ta muốn tổng bình phương sai số ($\text{SSE}$) giảm đi nhiều nhất.
Khai triển công thức $\text{SSE} = \sum y_i^2 - \frac{(\sum y_i)^2}{N}$, phần $\sum y_i^2$ ở cha và con tự triệt tiêu nhau! Do đó độ lợi (Gain) chỉ còn:
$$\text{Gain} = \frac{S_L^2}{N_L} + \frac{S_R^2}{N_R} - \frac{S_{\text{tổng}}^2}{N}$$
Nhờ vậy, ta chỉ cần sắp xếp các mẫu theo cột đặc trưng $f$, rồi quét 1 vòng từ trái sang phải, cộng dồn left_sum ($S_L$) và left_count ($N_L$) là tính được ngay Gain của mọi ngưỡng cắt.
Song song hóa bằng rayon:
Việc tìm ngưỡng cắt tốt nhất cho cột 0, cột 1, ..., cột $M$ hoàn toàn độc lập nhau. Dùng (0..n_features).into_par_iter() sẽ đẩy toàn bộ các cột lên mọi nhân CPU chạy cùng lúc.

Lộ trình 2 bước cho gbdt-from-scratch:

Bước 1: Tự viết lõi Cây quyết định hồi quy (DecisionTree) với thuật toán tìm điểm cắt song song bằng rayon và kiểm chứng trên dữ liệu phi tuyến.
Bước 2: Ghép hàng chục/hàng trăm DecisionTree thành mô hình GBDT (Gradient Boosted Trees) học nối tiếp phần dư (residuals) kèm tốc độ học (learning_rate) và đọc dữ liệu trực tiếp từ tệp CSV lớn.
Sang Project 3 (project cuối cùng của Nhóm 2 — Học máy Cổ điển): anomaly-kmeans-pca (linfa-clustering + linfa-reduction) — hệ thống phát hiện điểm bất thường (Anomaly Detection) trên dữ liệu cảm biến/log nhiều chiều bằng PCA + K-Means (và mở rộng sang DBSCAN ở Bước 2).

Trước khi đọc code, bạn chỉ cần nắm 3 ý cốt lõi của bài toán phát hiện bất thường không giám sát (Unsupervised Anomaly Detection):

Tại sao phải giảm chiều bằng PCA (linfa-reduction) trước?
Dữ liệu cảm biến/log thực tế thường có nhiều cột tương quan lẫn nhau (vd: CPU%, RAM%, Nhiệt độ, Điện áp, Độ trễ mạng...).
PCA (Principal Component Analysis) nén 5 chiều dữ liệu đó xuống còn 2 thành phần chính (PC1, PC2) giữ lại phần lớn phương sai (thông tin quan trọng nhất), vừa lọc bớt nhiễu vừa giúp tính khoảng cách nhanh và chính xác hơn.
Cách K-Means phát hiện điểm bất thường (Distance-based Anomaly):
K-Means gom các trạng thái hoạt động bình thường của hệ thống thành $K$ cụm (vd: cụm 0 = Nghỉ/Idle, cụm 1 = Tải vừa, cụm 2 = Tải cao) và tìm tâm cụm (centroid) của từng cụm.
Với mỗi điểm dữ liệu, ta tính khoảng cách Euclid từ nó tới tâm cụm gần nhất. Điểm nào nằm quá xa tâm cụm (vượt ngưỡng $\text{mean} + 2.5 \times \text{std}$) sẽ bị gắn cờ là Bất thường (Anomaly).
Không cần nhãn lúc huấn luyện:
Khác với Hồi quy hay SVM ở Project 1, ở đây ta không cần gán nhãn sẵn "bình thường/bất thường" để train — mô hình tự học cấu trúc cụm của dữ liệu bình thường rồi tự lôi các điểm lạc loài ra.

Lộ trình 2 bước cho anomaly-kmeans-pca:

Bước 1: Dựng pipeline Giảm chiều PCA (5D $\rightarrow$ 2D) $\rightarrow$ Gom cụm K-Means $\rightarrow$ Tính khoảng cách tới tâm cụm & Gắn cờ Anomaly trên dữ liệu cảm biến giả lập (có trộn sẵn 6 điểm lỗi).
Bước 2: Bổ sung thuật toán DBSCAN (phát hiện bất thường theo mật độ — điểm lạc loài tự động nhận nhãn None) và so sánh trực tiếp độ chính xác (Precision / Recall) giữa K-Means và DBSCAN.
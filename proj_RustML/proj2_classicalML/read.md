- Nhóm 2: Học máy Cổ điển (Classical Machine Learning)
Các thuật toán nhẹ, chạy cực nhanh và dễ giải thích cho dữ liệu dạng bảng.
linfa-tabular-pipeline (linfa + ndarray): Xây dựng pipeline huấn luyện Hồi quy tuyến tính, Logistic Regression và SVM, kèm chuẩn hóa dữ liệu và đánh giá Cross-Validation.
gbdt-from-scratch (rayon): Tự cài đặt cây quyết định (Decision Tree) và Gradient Boosted Trees (mô phỏng XGBoost thu nhỏ) chạy đa luồng trên dữ liệu CSV lớn.
anomaly-kmeans-pca (linfa-clustering + linfa-reduction): Gom cụm bằng K-Means/DBSCAN và giảm chiều bằng PCA để phát hiện điểm bất thường (Anomaly Detection) trong dữ liệu cảm biến/log.

# ---
cargo new anomaly-kmeans-pca
cd anomaly-kmeans-pca
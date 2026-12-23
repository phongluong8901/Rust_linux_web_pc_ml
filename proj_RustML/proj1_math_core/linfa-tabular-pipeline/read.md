Bắt đầu Nhóm 2 (Học máy Cổ điển — Classical Machine Learning) với Project 1: linfa-tabular-pipeline (linfa + ndarray) — xây dựng pipeline học máy hoàn chỉnh cho dữ liệu dạng bảng (tương đương scikit-learn bên Python).

Trước khi đọc code, bạn chỉ cần nắm 3 khái niệm cốt lõi của hệ sinh thái linfa:

Dataset<Records, Targets>: Cấu trúc dữ liệu trung tâm của linfa, gói gọn ma trận đặc trưng X (Array2<f64>, mỗi hàng là 1 mẫu, mỗi cột là 1 thuộc tính) và vector nhãn y (Array1<f64> cho hồi quy hoặc Array1<usize> cho phân loại).
Tránh rò rỉ dữ liệu (Data Leakage) khi chuẩn hóa: Khi dùng LinearScaler::standard() (đưa các cột về trung bình 0, độ lệch chuẩn 1), ta chỉ .fit() trên tập train, sau đó dùng đúng tham số đã học đó để .transform() lên cả train và test.
Lưu ý phiên bản ndarray: linfa 0.7 dùng ndarray 0.15 bên dưới, nên trong Cargo.toml ta bắt buộc khai báo ndarray = "0.15" để tránh lệch kiểu dữ liệu khi truyền vào Dataset.

Lộ trình 2 bước cho linfa-tabular-pipeline:

Bước 1: Dựng pipeline Chuẩn hóa (LinearScaler) $\rightarrow$ Chia train/test $\rightarrow$ Huấn luyện & Đánh giá cho Hồi quy tuyến tính (LinearRegression) và Phân loại nhị phân (LogisticRegression).
Bước 2: Bổ sung SVM (linfa-svm) với nhân RBF và đánh giá chéo K-Fold Cross-Validation (dataset.fold(k)).
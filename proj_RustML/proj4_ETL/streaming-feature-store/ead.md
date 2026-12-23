Sang Project 3 (project cuối cùng của Nhóm 4 — Dataframes & ETL): streaming-feature-store (tokio + polars) — xây dựng bộ tính toán đặc trưng cửa sổ trượt (rolling mean, rolling std, z-score) theo thời gian thực trên luồng dữ liệu đến liên tục.

Trước khi đọc code, bạn chỉ cần nắm 3 ý cốt lõi của kiến trúc Feature Store thời gian thực:

Tách luồng Producer – Consumer bằng tokio::sync::mpsc:
Producer (cảm biến/sàn giao dịch/log server) đẩy sự kiện liên tục vào kênh bất đồng bộ (channel).
Consumer (Feature Engine) nhận từng sự kiện, cập nhật trạng thái và tính toán đặc trưng mà không làm nghẽn bên gửi.
Cửa sổ trượt (Sliding Window) bằng VecDeque:
Để tính trung bình trượt của W = 10 mẫu gần nhất mà không tốn RAM vô hạn, ta dùng hàng đợi 2 đầu VecDeque<f64>: mỗi khi có mẫu mới push_back(), nếu vượt quá W thì pop_front() bỏ mẫu cũ nhất.
Tính đặc trưng tức thời bằng Polars Series:
Trên cửa sổ W phần tử hiện tại, ta bọc thành Series của Polars để tính mean, std và suy ra z_score = (x_hiện_tại - mean) / std. Khi |z_score| > 2.5, hệ thống lập tức gắn cờ SPIKE (Bất thường) ngay trong luồng.

Lộ trình 2 bước cho streaming-feature-store:

Bước 1: Dựng luồng bất đồng bộ tokio::sync::mpsc với 1 cảm biến, duy trì cửa sổ trượt VecDeque và tính rolling_mean, rolling_std, z_score bằng Polars theo thời gian thực.
Bước 2: Nâng cấp thành Multi-Entity Feature Store (Arc<RwLock<HashMap<...>>>) xử lý song song nhiều thiết bị cùng lúc và cho phép 1 task khác truy vấn (online serving) đặc trưng mới nhất bất kỳ lúc nào.
Tới Project 3 (project cuối của Phần 3): forge-queue — Distributed Task Queue (Mini Celery / Sidekiq).

Ở Bước 1, ta xây dựng nền tảng Bounded Queue & Backpressure dùng tokio::sync::mpsc::channel(capacity):

Hàng đợi giới hạn sức chứa (ví dụ capacity = 8 để dễ quan sát khi nghẽn).

Khi Producer bắn job nhanh hơn tốc độ Worker xử lý, .send(job).await sẽ tự động tạm dừng (backpressure) cho tới khi có slot trống, chống tràn RAM khi tải tăng đột biến.
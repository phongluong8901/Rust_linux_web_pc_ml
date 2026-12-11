Bắt đầu Project 2: bolt-ring — Lock-Free Ring Buffer / Event Bus (Kiểu LMAX Disruptor, 0 Mutex).

Ở Bước 1, ta xây dựng lõi SPSC (Single-Producer Single-Consumer) Lock-Free Ring Buffer thuần std không dùng bất kỳ Mutex hay RwLock nào, khai thác 4 kỹ thuật cốt lõi của lập trình hệ thống:

Kích thước lũy thừa của 2 (capacity = 1 << N): Thay phép chia lấy dư % (chậm trên CPU) bằng phép toán bit & (cap - 1) chạy trong 1 chu kỳ xung nhịp.

UnsafeCell<MaybeUninit<T>>: Cấp phát sẵn mảng cố định trên heap 1 lần duy nhất, không cấp phát/giải phóng động khi đẩy sự kiện.

Memory Ordering (Acquire / Release / Relaxed): Đồng bộ dữ liệu giữa 2 nhân CPU mà không cần khóa Mutex hay SeqCst đắt đỏ.

Drop an toàn: Giải phóng sạch các phần tử chưa kịp đọc khi hủy buffer để không rò rỉ RAM.

# ---
Project bolt-ring (Lock-Free Ring Buffer / Event Bus kiểu LMAX Disruptor) dùng để truyền dữ liệu/sự kiện cực nhanh giữa các luồng trong cùng một tiến trình mà không cần khóa Mutex và không cấp phát RAM động trên đường nóng (hot path).

Trong thực tế hệ thống, người ta dùng nó cho 3 bài toán chính:

Giao dịch tài chính / High-Frequency Trading (HFT) & Order Book:
Khớp lệnh hoặc nhận tick giá thị trường hàng triệu bản ghi/giây — nếu dùng Mutex, một luồng giữ khóa bị OS ngắt ngữ cảnh (context switch) sẽ làm trễ hàng chục micro giây; Ring Buffer giữ độ trễ ổn định ở mức nano giây.

Đường ống telemetry, log, cảm biến hoặc điều khiển robot (như luồng 50 Hz / cảm biến LiDAR, camera, IMU):
Một luồng sinh sự kiện/mẫu dữ liệu đẩy vào vòng đệm, các luồng xử lý phía sau kéo ra theo lô mà không tranh khóa, tránh nghẽn luồng chính.

Event Bus nội bộ (Pub/Sub nhiều Consumer):
Một luồng phát sự kiện (ví dụ gói tin mạng, lệnh điều khiển, trạng thái hệ thống) cho nhiều luồng xử lý song song (ghi log, tính metric, phân tích) đọc độc lập mà không phải nhân bản dữ liệu qua nhiều kênh riêng lẻ.
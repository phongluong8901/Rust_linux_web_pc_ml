Bắt đầu Project 1: mini-rayon — Custom Work-Stealing Thread Pool.Ở Bước 1, ta xây dựng nền tảng Fixed Thread Pool thuần thư viện chuẩn (std), nắm chắc 3 kỹ thuật cốt lõi trước khi nâng cấp lên Work-Stealing ở Bước 2:Đóng gói mọi closure thành kiểu động type Job = Box<dyn FnOnce() + Send + 'static>.Dùng std::sync::mpsc kết hợp Arc<Mutex<Receiver<Job>>> để $N$ OS thread cùng chia sẻ 1 hàng đợi việc.Cài đặt trait Drop cho ThreadPool: khi pool ra khỏi scope, đóng kênh Sender và gọi .join() từng luồng để tắt sạch sẽ không làm rơi task đang chạy dở.

# ---
2. Project này (mini-rayon) có tác dụng gì trong thực tế?
Nó là bộ não điều phối đa nhân CPU (Work-Stealing Scheduler) — thứ nằm bên dưới Rayon, Tokio runtime, Go runtime, và Java ForkJoinPool.

Cụ thể nó giải quyết 3 bài toán thực tế mà Thread Pool thường (dùng 1 Mutex chung như Bước 1) làm rất tệ:

Chống nghẽn khóa (Lock Contention) khi nhiều nhân CPU:

Nếu máy có 16 nhân mà cả 16 nhân cứ phải xếp hàng chờ khóa 1 cái Mutex chung để lấy task (như Bước 1), CPU sẽ tốn phần lớn thời gian chờ khóa thay vì làm việc.

Với Work-Stealing, mỗi nhân tự lấy việc ở Local Queue riêng (không cần khóa), tốc độ tăng gần tuyến tính theo số nhân.

Tự cân bằng tải khi độ nặng các task không đều:

Giả sử bạn chia 1000 ảnh ra xử lý cho 8 luồng: luồng #1 xui xẻo dính toàn ảnh 4K nặng, luồng #2 gặp toàn ảnh nhỏ làm xong sớm.

Thay vì luồng #2 ngồi chơi chờ luồng #1 (lãng phí CPU), luồng #2 sẽ tự động chui sang hàng đợi của luồng #1 trộm bớt ảnh về làm phụ.

Ứng dụng trực tiếp:

Xử lý ảnh / video, nén dữ liệu, băm blake3 hàng nghìn file song song.

Quét dữ liệu lớn (Data Processing / ETL), chạy mô phỏng vật lý / AI trên CPU.

Lập lịch hàng nghìn task bất đồng bộ (đây chính là cách Tokio chạy các tokio::spawn của bạn ở 3 project mạng trước đó).
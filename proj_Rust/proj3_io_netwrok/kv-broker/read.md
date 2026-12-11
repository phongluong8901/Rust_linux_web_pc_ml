Bắt đầu Project 2: kv-broker — In-Memory Telemetry & Event Bus (Mini Redis chuẩn RESP).

Lộ trình 4 bước thực chiến:

Bước 1: Tự viết bộ parse & đóng gói giao thức RESP (REdis Serialization Protocol) bằng bytes::BytesMut, lưu trữ đồng thời không nghẽn cổ chai với DashMap, hỗ trợ PING, ECHO, SET, GET, DEL.

Bước 2: Cơ chế TTL & EXPIRE / TTL (kiểm tra hết hạn khi đọc + luồng dọn rác nền) để làm bảng trạng thái sống/chết của hàng nghìn node/worker.

Bước 3: PUB/SUB Event Bus (PUBLISH, SUBSCRIBE) bằng tokio::sync::broadcast để phát tán luồng sự kiện thời gian thực.

Bước 4: AOF Persistence (Append-Only File) — ghi log lệnh xuống đĩa bất đồng bộ và tự động khôi phục dữ liệu khi khởi động lại server. 

# ---
Bước 3 này đang xây PUB/SUB Event Bus (mô hình Phát thanh – Nghe đài) bên trong kv-broker.

Tại sao phải mở 3 cửa sổ PowerShell?
Vì mô hình Pub/Sub luôn có 3 vai trò độc lập chạy song song:

Cửa sổ 1 — Broker (kv-broker Server): Đóng vai trạm trung chuyển. Nó không tự tạo tin nhắn, chỉ làm nhiệm vụ quản lý các kênh (như kênh alerts) và chuyển tiếp tin ngay lập tức.

Cửa sổ 2 — Subscriber (Người nghe): Kết nối vào Broker rồi chạy lệnh SUBSCRIBE alerts. Từ lúc đó cửa sổ này bị khóa ở chế độ chỉ đứng chờ nhận tin, không gõ lệnh khác được nữa.

Cửa sổ 3 — Publisher (Người phát): Phải mở cửa sổ riêng để gửi lệnh PUBLISH alerts "..." lên Broker. Ngay khi cửa sổ 3 bắn tin, Broker lập tức đẩy bản sao sang cửa sổ 2 (và bất kỳ cửa sổ Subscriber nào khác đang nghe cùng kênh alerts).
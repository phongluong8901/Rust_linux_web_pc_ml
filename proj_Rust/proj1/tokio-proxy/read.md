Chốt Project 2: Async Networking với Tokio (mục tiêu cuối cùng: TCP Reverse Proxy / Load Balancer chịu tải hàng nghìn kết nối).

Ta tiếp tục chia nhỏ làm 5 bước, mỗi bước chỉ học đúng 1–2 khái niệm mới:

Bước 1: Mở cổng TCP và nhận 1 kết nối đầu tiên (Echo Server).

Bước 2: Dùng tokio::spawn để tiếp nhận nhiều kết nối cùng lúc.

Bước 3: Dùng broadcast channel để các client nói chuyện được với nhau.

Bước 4: Nối 2 đường ống mạng lại thành TCP Reverse Proxy (copy_bidirectional).

Bước 5: Thêm Load Balancer (chia tải nhiều server) + tắt server êm đẹp khi bấm Ctrl + C.

# ---
cargo run

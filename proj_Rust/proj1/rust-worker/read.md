Giờ ta bước sang Project 4 (Boss Project): rust-worker — Cross-Platform Remote Worker Agent.
Con này gom toàn bộ 3 mảng trên vào một file chạy (.exe trên Windows / binary trên Linux) nhẹ vài MB: tự mở kết nối ngược (Reverse WebSocket) về máy chủ điều khiển (Master), gửi nhịp tim (Heartbeat), nhận lệnh từ xa, chạy tiến trình OS và stream log stdout/stderr về theo thời gian thực.

Ta tiếp tục chia nhỏ thành 5 bước:

Bước 1: Kết nối WebSocket 2 chiều giữa Master và Worker.

Bước 2: Chuẩn hóa gói tin JSON bằng serde (Register, Heartbeat, ExecTask, TaskOutput).

Bước 3: Vừa bắn Heartbeat mỗi 3 giây, vừa lắng nghe lệnh từ Master qua tokio::select!.

Bước 4: Thực thi lệnh OS bất đồng bộ (tokio::process::Command) và stream log từng dòng về Master.

Bước 5: Ghép thành Worker hoàn chỉnh (tự động reconnect khi rớt mạng + gửi kèm thông số RAM/CPU).

# ---

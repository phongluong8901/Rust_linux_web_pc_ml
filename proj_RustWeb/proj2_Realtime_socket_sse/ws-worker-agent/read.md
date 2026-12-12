Sang Nhóm 2 — Project 2: ws-worker-agent (Chương trình Worker chạy ngầm trên máy Windows/Linux, chủ động kết nối ngược về ws-control-hub để nhận và thực thi lệnh).

Project này ghép cặp trực tiếp với ws-control-hub bạn vừa hoàn thành ở bài trước. Lộ trình 4 bước:

Bước 1: Khởi tạo ws-worker-agent, kết nối WebSocket tới Hub bằng tokio-tungstenite, tách kênh đọc/ghi (split) để nhận lệnh.

Bước 2: Dùng tokio::select! + interval để tự động bắn Heartbeat định kỳ song song với việc đứng chờ lệnh từ Hub.

Bước 3: Thực thi lệnh OS thật bằng tokio::process::Command (có gắn timeout chống treo) và đẩy kết quả stdout/stderr ngược về Hub.

Bước 4: Chuẩn hóa gói tin JSON + vòng lặp Auto-Reconnect (Exponential Backoff) tự nối lại khi Hub tắt hoặc rớt mạng.
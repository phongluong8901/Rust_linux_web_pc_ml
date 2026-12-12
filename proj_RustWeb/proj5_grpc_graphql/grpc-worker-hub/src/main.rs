// 7. Chạy và kiểm tra
// Mở 2 cửa sổ PowerShell tại thư mục grpc-worker-hub:

// Cửa sổ 1 (chạy Server):

// PowerShell

// cargo run --bin server
// Cửa sổ 2 (chạy Client):

// PowerShell

// cargo run --bin client
// Cửa sổ Server sẽ in [Master] Nhan heartbeat tu 'worker-win-01' | CPU: 37% | RAM: 2048 MB, còn Client nhận lại HeartbeatResp { ok: true, message: "Master da ghi nhan worker 'worker-win-01'" }.

// ---
// Sang Bước 2: Server Streaming RPC — Client gửi 1 yêu cầu duy nhất (StreamMetrics), Server giữ nguyên kết nối HTTP/2 đó và đẩy liên tục từng gói metrics/log về cho Client theo thời gian thực.

// 5. Chạy và kiểm tra
// Tắt server cũ (Ctrl + C) rồi chạy lại trên 2 cửa sổ PowerShell:

// Cửa sổ 1: cargo run --bin server

// Cửa sổ 2: cargo run --bin client

// Cửa sổ Client sẽ in từng dòng [Worker] Nhan stream #1 ... #5 cách nhau đúng 1 giây trên cùng một kết nối HTTP/2.

// ---
// Sang Bước 3 (bước cuối của grpc-worker-hub): Bidirectional Streaming RPC — Master và Worker mở 1 ống dẫn 2 chiều trên HTTP/2 để vừa gửi vừa nhận lệnh song song.

// 4. Chạy và kiểm tra
// Tắt server cũ (Ctrl + C) rồi chạy lại trên 2 cửa sổ PowerShell:

// Cửa sổ 1: cargo run --bin server

// Cửa sổ 2: cargo run --bin client

// Bạn sẽ thấy Client chạy trọn cả 3 kiểu gRPC: Unary (SendHeartbeat) → Server Streaming (StreamMetrics) → Bidirectional Streaming (CommandChannel trao đổi READY -> RUN_SCAN_DISK, DONE_SCAN -> SYNC_LOGS, DONE_SYNC -> SLEEP).

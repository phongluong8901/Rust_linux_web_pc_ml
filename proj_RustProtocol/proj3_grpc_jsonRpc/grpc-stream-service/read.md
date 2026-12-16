Bắt đầu Nhóm 3 (RPC & Tuần tự hóa Hiệu năng cao) với Project 1: grpc-stream-service (tonic + prost) — dựng dịch vụ gRPC chuẩn HTTP/2 + Protocol Buffers thuần Rust.
Lộ trình 3 bước cho grpc-stream-service:
Bước 1: Định nghĩa file .proto, cấu hình build.rs tự sinh code Rust (tích hợp sẵn protoc-bin-vendored để chạy ngay trên Windows không cần cài tay protoc), hiện thực 2 kiểu đầu tiên: Unary RPC và Server Streaming RPC.
Bước 2: Bổ sung 2 kiểu còn lại: Client Streaming RPC (Client gửi luồng dữ liệu, Server tổng hợp trả 1 kết quả) và Bidirectional Streaming RPC (2 chiều song công độc lập).
Bước 3: Gắn gRPC Interceptor kiểm tra xác thực API Key / Bearer Token qua HTTP/2 Metadata (chặn ngay request không hợp lệ với mã UNAUTHENTICATED).
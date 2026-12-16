- Nhóm 3: RPC & Tuần tự hóa Hiệu năng cao (gRPC, JSON-RPC, Zero-Copy)
Giao tiếp giữa các microservice, tiến trình cục bộ (IPC) và công cụ AI/Editor.
grpc-stream-service (tonic + prost): Định nghĩa .proto và dựng đủ 4 kiểu gRPC (Unary, Server Streaming, Client Streaming, Bidirectional Streaming) kèm Interceptor kiểm tra JWT/API Key.
jsonrpc-ipc-server (tokio + serde_json): Hiện thực chuẩn JSON-RPC 2.0 (nền tảng của LSP và MCP) chạy qua stdio hoặc Named Pipe (Windows) / Unix Domain Socket (Linux).
zero-copy-rpc (rkyv + tokio): Xây dựng RPC nhị phân dùng Zero-Copy Deserialization — đọc trực tiếp struct từ buffer mạng mà không cần cấp phát bộ nhớ hay giải mã trung gian.

# ---
cargo new grpc-stream-service
cd grpc-stream-service
mkdir proto

- 
cargo new jsonrpc-ipc-server
cd jsonrpc-ipc-server

- 
cargo new zero-copy-rpc
cd zero-copy-rpc
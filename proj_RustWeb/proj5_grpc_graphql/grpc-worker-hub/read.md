Sang Nhóm 5 — Project 8: grpc-worker-hub (tonic + Protocol Buffers).

Khác với REST API dùng JSON (chuỗi text nặng, phải parse thủ công), gRPC chạy trên HTTP/2 và đóng gói dữ liệu nhị phân bằng Protocol Buffers (.proto):

Nhanh hơn và nhẹ băng thông hơn REST/JSON nhiều lần — rất hợp cho giao tiếp giữa Master–Worker, microservice hoặc node robot/AIoT.

Chỉ cần viết 1 file .proto làm hợp đồng chung, tonic-build sẽ tự sinh toàn bộ struct, code Server trait và code Client lúc biên dịch.

Lộ trình 3 bước:

Bước 1: Viết file proto/worker.proto, dựng gRPC Server (server.rs) và gRPC Client (client.rs) gọi Unary RPC (SendHeartbeat).

Bước 2: Thêm Server Streaming để Server đẩy luồng log/metrics liên tục về Client trên 1 kết nối HTTP/2.

Bước 3: Thêm Bidirectional Streaming để Master giao lệnh và Worker trả kết quả song song 2 chiều.
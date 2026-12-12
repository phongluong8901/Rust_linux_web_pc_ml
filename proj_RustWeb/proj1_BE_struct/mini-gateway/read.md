Bắt đầu Nhóm 1 — Project 1: mini-gateway (API Gateway & Rate Limiter).

Lộ trình 4 bước cho mini-gateway:

Bước 1: Dựng Reverse Proxy cơ bản (axum + reqwest) chuyển tiếp toàn bộ HTTP request (method, path, query, headers, body) sang backend đích.

Bước 2: Viết Middleware Rate Limiter (Token Bucket) giới hạn lưu lượng theo IP, trả về 429 Too Many Requests khi vượt ngưỡng.

Bước 3: Thêm Middleware Xác thực (API Key) & Đo độ trễ (tự gắn header X-Gateway-Latency-Ms).

Bước 4: Routing đa dịch vụ (chuyển /service-a/* và /service-b/* sang 2 backend khác nhau) + kiểm thử tải đồng thời.

# ---
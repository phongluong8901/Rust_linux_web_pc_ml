Bắt đầu Nhóm 2 (Web & Giao thức Thời gian thực) với Project 1: http1-from-scratch (tokio) — tự viết HTTP/1.1 Server từ TcpListener thuần, không dùng bất kỳ framework web nào.
Lộ trình 3 bước cho http1-from-scratch:
Bước 1: Tự đọc và phân tích (parse) HTTP/1.1 Request Line & Headers từ TcpStream, định tuyến cơ bản (/, /headers, 404) và tự ghép gói tin HTTP/1.1 Response chuẩn (\r\n\r\n).
Bước 2: Hỗ trợ HTTP Keep-Alive (tái sử dụng 1 kết nối TCP cho nhiều request liên tiếp kèm Idle Timeout) và phục vụ file tĩnh (tự nhận diện Content-Type + chống lỗi Path Traversal ../).
Bước 3: Hiện thực Chunked Transfer Encoding (Transfer-Encoding: chunked) để truyền dữ liệu dạng luồng (streaming) không cần biết trước Content-Length.

# ---
Bước 1: Parse Request Line / Headers & Trả về HTTP/1.1 Response thuần
Cấu trúc gói tin HTTP/1.1 Request đi qua TCP:
GET /headers HTTP/1.1\r\n
Host: 127.0.0.1:18081\r\n
User-Agent: curl/8.x\r\n
\r\n
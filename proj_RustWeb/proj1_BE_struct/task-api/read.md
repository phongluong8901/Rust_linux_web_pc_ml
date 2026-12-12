Sang Nhóm 1 — Project 2: task-api (REST API chuẩn Production với axum + sqlx SQLite + JWT Auth).

Lộ trình 4 bước cho task-api:

Bước 1: Khởi tạo project, kết nối SQLite qua sqlx::SqlitePool, tự tạo bảng tasks và viết 2 endpoint đầu tiên (POST /tasks, GET /tasks).

Bước 2: Hoàn thiện CRUD (GET /tasks/{id}, PATCH /tasks/{id}, DELETE /tasks/{id}) + chuẩn hóa xử lý lỗi trả về JSON (AppError).

Bước 3: Thêm xác thực JWT (POST /auth/register, POST /auth/login) và Middleware bảo vệ API (mỗi user chỉ thấy và sửa task của riêng mình).

Bước 4: Phân trang (?page=1&limit=10), lọc trạng thái (?completed=true) và Upload file đính kèm dạng stream không tốn RAM.
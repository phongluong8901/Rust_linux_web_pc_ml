// Sang Bước 2: Hoàn thiện CRUD (GET / PATCH / DELETE /tasks/{id}) & Chuẩn hóa lỗi JSON (AppError).

use axum::{
    extract::{Path, State}, // [M] Thêm Path để trích xuất tham số {id} từ URL
    http::StatusCode,
    response::{IntoResponse, Response}, // [M] Thêm Response để tự định nghĩa kiểu trả về cho AppError
    routing::get,
    Json, Router,
};
use serde::{Deserialize, Serialize};
use serde_json::json; // [M] Macro tạo nhanh object JSON cho thông báo lỗi
use sqlx::{sqlite::SqlitePoolOptions, FromRow, SqlitePool};
use tokio::net::TcpListener;

enum AppError { // [M] Tập trung toàn bộ các loại lỗi của API vào 1 enum duy nhất
    BadRequest(String), // [M] Lỗi dữ liệu đầu vào không hợp lệ (HTTP 400)
    NotFound(String), // [M] Lỗi không tìm thấy bản ghi trong DB (HTTP 404)
    DbError(sqlx::Error), // [M] Lỗi phát sinh từ SQLite/SQLx (HTTP 500)
}

impl From<sqlx::Error> for AppError { // [M] Tự động chuyển đổi sqlx::Error sang AppError để dùng toán tử `?`
    fn from(err: sqlx::Error) -> Self { // [M] Hàm chuyển đổi bắt buộc của trait From
        AppError::DbError(err) // [M] Bọc lỗi SQLx vào biến thể DbError
    }
}

impl IntoResponse for AppError { // [M] Dạy Axum cách biến AppError thành HTTP Response chuẩn JSON
    fn into_response(self) -> Response { // [M] Hàm chuyển đổi sang Response của Axum
        let (status, message) = match self { // [M] Ánh xạ từng loại lỗi sang mã HTTP và thông báo tương ứng
            AppError::BadRequest(msg) => (StatusCode::BAD_REQUEST, msg), // [M] Trả mã 400 kèm lý do
            AppError::NotFound(msg) => (StatusCode::NOT_FOUND, msg), // [M] Trả mã 404 kèm lý do
            AppError::DbError(e) => (StatusCode::INTERNAL_SERVER_ERROR, format!("Loi DB: {}", e)), // [M] Trả mã 500
        };
        (status, Json(json!({ "error": message }))).into_response() // [M] Đóng gói lỗi thành JSON {"error": "..."}
    }
}

#[derive(Debug, Serialize, FromRow)]
struct Task {
    id: i64,
    title: String,
    completed: bool,
}

#[derive(Debug, Deserialize)]
struct CreateTaskReq {
    title: String,
}

#[derive(Debug, Deserialize)] // [M] Struct đọc dữ liệu cập nhật từ JSON client gửi lên
struct UpdateTaskReq { // [M] Cho phép cập nhật một phần (chỉ sửa title, chỉ sửa completed, hoặc cả hai)
    title: Option<String>, // [M] None nếu client không gửi trường title
    completed: Option<bool>, // [M] None nếu client không gửi trường completed
}

async fn create_task(
    State(pool): State<SqlitePool>,
    Json(payload): Json<CreateTaskReq>,
) -> Result<impl IntoResponse, AppError> { // [M] Đổi kiểu trả về sang Result để dùng `?` và AppError
    let title = payload.title.trim();
    if title.is_empty() {
        return Err(AppError::BadRequest("Title khong duoc de trong".into())); // [M] Trả lỗi 400 dạng JSON
    }

    let task = sqlx::query_as::<_, Task>( // [M] Hứng trực tiếp Task bằng toán tử `?` thay vì match thủ công
        "INSERT INTO tasks (title, completed) VALUES (?, 0) RETURNING id, title, completed",
    )
    .bind(title)
    .fetch_one(&pool)
    .await?; // [M] Nếu lỗi DB, tự động chuyển thành AppError::DbError và thoát hàm

    Ok((StatusCode::CREATED, Json(task))) // [M] Trả về 201 Created kèm JSON task mới
}

async fn list_tasks(State(pool): State<SqlitePool>) -> Result<Json<Vec<Task>>, AppError> { // [M] Trả về Result<Json, AppError>
    let tasks = sqlx::query_as::<_, Task>( // [M] Hứng trực tiếp Vec<Task>
        "SELECT id, title, completed FROM tasks ORDER BY id DESC",
    )
    .fetch_all(&pool)
    .await?; // [M] Tự động đẩy lỗi DB ra AppError nếu truy vấn thất bại

    Ok(Json(tasks)) // [M] Trả về 200 OK kèm danh sách task
}

async fn get_task( // [M] Handler xử lý GET /tasks/{id}
    State(pool): State<SqlitePool>, // [M] Lấy pool kết nối SQLite
    Path(id): Path<i64>, // [M] Trích xuất số nguyên id từ đường dẫn URL
) -> Result<Json<Task>, AppError> { // [M] Trả về Task hoặc lỗi AppError (404 / 500)
    let task = sqlx::query_as::<_, Task>( // [M] Truy vấn 1 bản ghi theo id
        "SELECT id, title, completed FROM tasks WHERE id = ?", // [M] Câu lệnh lọc theo khóa chính id
    )
    .bind(id) // [M] Gán giá trị id vào dấu `?`
    .fetch_optional(&pool) // [M] Trả về Option<Task>: Some nếu thấy, None nếu không tồn tại
    .await? // [M] Bắt lỗi kết nối/cú pháp SQL nếu có
    .ok_or_else(|| AppError::NotFound(format!("Khong tim thay task id = {}", id)))?; // [M] Biến None thành lỗi 404

    Ok(Json(task)) // [M] Trả về 200 OK kèm JSON của task
}

async fn update_task( // [M] Handler xử lý PATCH /tasks/{id}
    State(pool): State<SqlitePool>, // [M] Lấy pool kết nối SQLite
    Path(id): Path<i64>, // [M] Trích xuất id cần cập nhật từ URL
    Json(payload): Json<UpdateTaskReq>, // [M] Đọc các trường cần sửa từ body JSON
) -> Result<Json<Task>, AppError> { // [M] Trả về Task sau khi cập nhật hoặc lỗi AppError
    let clean_title = match payload.title { // [M] Kiểm tra nếu client có gửi lên trường title mới
        Some(t) => { // [M] Trường hợp có gửi title
            let trimmed = t.trim().to_string(); // [M] Cắt khoảng trắng thừa
            if trimmed.is_empty() { // [M] Không cho phép cập nhật thành chuỗi rỗng
                return Err(AppError::BadRequest("Title khong duoc de trong".into())); // [M] Trả lỗi 400
            }
            Some(trimmed) // [M] Giữ lại title hợp lệ
        }
        None => None, // [M] Client không gửi title -> giữ nguyên giá trị cũ trong DB
    };

    let task = sqlx::query_as::<_, Task>( // [M] Cập nhật linh hoạt và trả về bản ghi mới nhất
        "UPDATE tasks SET title = COALESCE(?, title), completed = COALESCE(?, completed) WHERE id = ? RETURNING id, title, completed", // [M] COALESCE giữ giá trị cũ nếu tham số là NULL
    )
    .bind(clean_title) // [M] Nếu None sẽ bind thành NULL vào SQLite
    .bind(payload.completed) // [M] Nếu None sẽ bind thành NULL vào SQLite
    .bind(id) // [M] Điều kiện WHERE id = ?
    .fetch_optional(&pool) // [M] Trả về None nếu không có dòng nào khớp id
    .await? // [M] Bắt lỗi DB nếu có
    .ok_or_else(|| AppError::NotFound(format!("Khong tim thay task id = {}", id)))?; // [M] Không có id -> trả 404

    Ok(Json(task)) // [M] Trả về 200 OK kèm task đã cập nhật
}

async fn delete_task( // [M] Handler xử lý DELETE /tasks/{id}
    State(pool): State<SqlitePool>, // [M] Lấy pool kết nối SQLite
    Path(id): Path<i64>, // [M] Trích xuất id cần xóa từ URL
) -> Result<StatusCode, AppError> { // [M] Trả về mã 204 No Content nếu xóa thành công
    let res = sqlx::query("DELETE FROM tasks WHERE id = ?") // [M] Thực thi câu lệnh xóa theo id
        .bind(id) // [M] Gán giá trị id vào dấu `?`
        .execute(&pool) // [M] Chạy lệnh xóa và nhận thông tin số dòng bị tác động
        .await?; // [M] Bắt lỗi DB nếu có

    if res.rows_affected() == 0 { // [M] Nếu số dòng bị xóa bằng 0 nghĩa là id không tồn tại
        return Err(AppError::NotFound(format!("Khong tim thay task id = {}", id))); // [M] Trả lỗi 404
    }

    Ok(StatusCode::NO_CONTENT) // [M] Xóa thành công: trả mã 204 (không kèm body)
}

#[tokio::main]
async fn main() {
    let pool = SqlitePoolOptions::new()
        .max_connections(5)
        .connect("sqlite:tasks.db?mode=rwc")
        .await
        .expect("Khong ket noi duoc SQLite");

    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS tasks (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            title TEXT NOT NULL,
            completed BOOLEAN NOT NULL DEFAULT 0
        )
        "#,
    )
    .execute(&pool)
    .await
    .expect("Khong tao duoc bang tasks");

    let app = Router::new()
        .route("/tasks", get(list_tasks).post(create_task))
        .route("/tasks/{id}", get(get_task).patch(update_task).delete(delete_task)) // [M] Đăng ký route GET, PATCH, DELETE theo id
        .with_state(pool);

    let listener = TcpListener::bind("127.0.0.1:3000").await.unwrap();
    println!("Task API dang chay tai http://127.0.0.1:3000");
    axum::serve(listener, app).await.unwrap();
}

// 2. Chạy và kiểm tra toàn bộ CRUD + Lỗi JSON
// Terminal 1:

// PowerShell


// cargo run
// Terminal 2:

// PowerShell


// # 1. Lấy chi tiết task id = 1
// Invoke-RestMethod -Uri "http://127.0.0.1:3000/tasks/1" -Method Get

// # 2. Đánh dấu hoàn thành task id = 1 (PATCH)
// Invoke-RestMethod -Uri "http://127.0.0.1:3000/tasks/1" -Method Patch -ContentType "application/json" -Body '{"completed": true}'

// # 3. Xóa task id = 2 (DELETE)
// Invoke-RestMethod -Uri "http://127.0.0.1:3000/tasks/2" -Method Delete

// # 4. Thử gọi vào id không tồn tại để kiểm tra JSON lỗi 404 từ AppError
// curl.exe -i http://127.0.0.1:3000/tasks/999
// Sang Bước 4 (Bước cuối của task-api): Phân trang (?page=&limit=), Lọc trạng thái (?completed=) & Upload file dạng Stream.

use argon2::{
    password_hash::{rand_core::OsRng, PasswordHash, PasswordHasher, PasswordVerifier, SaltString},
    Argon2,
};
use axum::{
    extract::{Multipart, Path, Query, Request, State}, // [M] Thêm Multipart (upload stream) và Query (đọc ?page=&limit=)
    http::{header, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
    Extension, Json, Router,
};
use jsonwebtoken::{decode, encode, DecodingKey, EncodingKey, Header, Validation};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{sqlite::SqlitePoolOptions, FromRow, SqlitePool};
use std::{
    path::Path as StdPath, // [M] Đổi tên thành StdPath để tránh trùng với axum::extract::Path
    time::{SystemTime, UNIX_EPOCH},
};
use tokio::{
    fs::{self, File}, // [M] Thao tác tạo thư mục và ghi file bất đồng bộ
    io::AsyncWriteExt, // [M] Trait cung cấp hàm write_all và flush bất đồng bộ cho File
    net::TcpListener,
};

const JWT_SECRET: &[u8] = b"super-secret-key-change-me";

enum AppError {
    BadRequest(String),
    Unauthorized(String),
    NotFound(String),
    DbError(sqlx::Error),
    IoError(std::io::Error), // [M] Lỗi đọc/ghi file trên ổ đĩa (HTTP 500)
}

impl From<sqlx::Error> for AppError {
    fn from(err: sqlx::Error) -> Self {
        AppError::DbError(err)
    }
}

impl From<std::io::Error> for AppError { // [M] Tự động chuyển std::io::Error sang AppError khi dùng `?`
    fn from(err: std::io::Error) -> Self { // [M] Hàm chuyển đổi bắt buộc của trait From
        AppError::IoError(err) // [M] Bọc lỗi I/O vào biến thể IoError
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        let (status, message) = match self {
            AppError::BadRequest(msg) => (StatusCode::BAD_REQUEST, msg),
            AppError::Unauthorized(msg) => (StatusCode::UNAUTHORIZED, msg),
            AppError::NotFound(msg) => (StatusCode::NOT_FOUND, msg),
            AppError::DbError(e) => (StatusCode::INTERNAL_SERVER_ERROR, format!("Loi DB: {}", e)),
            AppError::IoError(e) => (StatusCode::INTERNAL_SERVER_ERROR, format!("Loi File: {}", e)), // [M] Trả mã 500 khi lỗi ổ đĩa
        };
        (status, Json(json!({ "error": message }))).into_response()
    }
}

#[derive(Debug, FromRow)]
struct UserRow {
    id: i64,
    username: String,
    password_hash: String,
}

#[derive(Debug, Deserialize)]
struct AuthReq {
    username: String,
    password: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct Claims {
    sub: i64,
    username: String,
    exp: usize,
}

#[derive(Debug, Serialize, FromRow)]
struct Task {
    id: i64,
    title: String,
    completed: bool,
    attachment_path: Option<String>, // [M] Đường dẫn file đính kèm (None nếu chưa upload)
}

#[derive(Debug, Deserialize)]
struct CreateTaskReq {
    title: String,
}

#[derive(Debug, Deserialize)]
struct UpdateTaskReq {
    title: Option<String>,
    completed: Option<bool>,
}

#[derive(Debug, Deserialize)] // [M] Struct đọc tham số truy vấn trên URL (?page=1&limit=5&completed=true)
struct TaskQuery { // [M] Tất cả đều là Option để client có thể bỏ qua nếu dùng mặc định
    page: Option<i64>, // [M] Số trang hiện tại (bắt đầu từ 1)
    limit: Option<i64>, // [M] Số bản ghi tối đa trên mỗi trang
    completed: Option<bool>, // [M] Lọc theo trạng thái hoàn thành (true / false)
}

#[derive(Debug, Serialize)] // [M] Cấu trúc JSON trả về kèm thông tin phân trang
struct PaginatedTasks { // [M] Giúp frontend biết tổng số bản ghi để vẽ nút chuyển trang
    page: i64, // [M] Trang hiện tại
    limit: i64, // [M] Kích thước trang
    total: i64, // [M] Tổng số task khớp điều kiện lọc
    items: Vec<Task>, // [M] Danh sách task của trang hiện tại
}

async fn register(
    State(pool): State<SqlitePool>,
    Json(payload): Json<AuthReq>,
) -> Result<impl IntoResponse, AppError> {
    let username = payload.username.trim();
    if username.is_empty() || payload.password.len() < 6 {
        return Err(AppError::BadRequest(
            "Username khong duoc trong va password phai >= 6 ky tu".into(),
        ));
    }

    let salt = SaltString::generate(&mut OsRng);
    let password_hash = Argon2::default()
        .hash_password(payload.password.as_bytes(), &salt)
        .map_err(|_| AppError::BadRequest("Khong the ma hoa mat khau".into()))?
        .to_string();

    let res = sqlx::query_scalar::<_, i64>(
        "INSERT INTO users (username, password_hash) VALUES (?, ?) RETURNING id",
    )
    .bind(username)
    .bind(&password_hash)
    .fetch_one(&pool)
    .await;

    let user_id = match res {
        Ok(id) => id,
        Err(sqlx::Error::Database(e)) if e.is_unique_violation() => {
            return Err(AppError::BadRequest("Username da ton tai".into()));
        }
        Err(e) => return Err(AppError::DbError(e)),
    };

    Ok((
        StatusCode::CREATED,
        Json(json!({ "id": user_id, "username": username })),
    ))
}

async fn login(
    State(pool): State<SqlitePool>,
    Json(payload): Json<AuthReq>,
) -> Result<impl IntoResponse, AppError> {
    let user = sqlx::query_as::<_, UserRow>(
        "SELECT id, username, password_hash FROM users WHERE username = ?",
    )
    .bind(payload.username.trim())
    .fetch_optional(&pool)
    .await?
    .ok_or_else(|| AppError::Unauthorized("Sai username hoac password".into()))?;

    let parsed_hash = PasswordHash::new(&user.password_hash)
        .map_err(|_| AppError::Unauthorized("Du lieu mat khau loi".into()))?;

    Argon2::default()
        .verify_password(payload.password.as_bytes(), &parsed_hash)
        .map_err(|_| AppError::Unauthorized("Sai username hoac password".into()))?;

    let exp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as usize
        + 24 * 3600;

    let claims = Claims {
        sub: user.id,
        username: user.username,
        exp,
    };

    let token = encode(
        &Header::default(),
        &claims,
        &EncodingKey::from_secret(JWT_SECRET),
    )
    .map_err(|_| AppError::Unauthorized("Khong tao duoc token".into()))?;

    Ok(Json(json!({ "token": token })))
}

async fn auth_middleware(mut req: Request, next: Next) -> Result<Response, AppError> {
    let auth_header = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .ok_or_else(|| AppError::Unauthorized("Thieu header Authorization".into()))?;

    let token = auth_header
        .strip_prefix("Bearer ")
        .ok_or_else(|| AppError::Unauthorized("Sai dinh dang Bearer token".into()))?;

    let token_data = decode::<Claims>(
        token,
        &DecodingKey::from_secret(JWT_SECRET),
        &Validation::default(),
    )
    .map_err(|_| AppError::Unauthorized("Token khong hop le hoac da het han".into()))?;

    req.extensions_mut().insert(token_data.claims.sub);
    Ok(next.run(req).await)
}

async fn create_task(
    State(pool): State<SqlitePool>,
    Extension(user_id): Extension<i64>,
    Json(payload): Json<CreateTaskReq>,
) -> Result<impl IntoResponse, AppError> {
    let title = payload.title.trim();
    if title.is_empty() {
        return Err(AppError::BadRequest("Title khong duoc de trong".into()));
    }

    let task = sqlx::query_as::<_, Task>(
        "INSERT INTO tasks (user_id, title, completed) VALUES (?, ?, 0) RETURNING id, title, completed, attachment_path", // [M] Trả thêm cột attachment_path
    )
    .bind(user_id)
    .bind(title)
    .fetch_one(&pool)
    .await?;

    Ok((StatusCode::CREATED, Json(task)))
}

async fn list_tasks(
    State(pool): State<SqlitePool>,
    Extension(user_id): Extension<i64>,
    Query(params): Query<TaskQuery>, // [M] Trích xuất tham số ?page=&limit=&completed= từ URL
) -> Result<Json<PaginatedTasks>, AppError> { // [M] Trả về dữ liệu kèm thông tin phân trang
    let page = params.page.unwrap_or(1).max(1); // [M] Mặc định trang 1, không cho phép số âm hoặc 0
    let limit = params.limit.unwrap_or(10).clamp(1, 100); // [M] Mặc định 10 mục/trang, giới hạn tối đa 100
    let offset = (page - 1) * limit; // [M] Tính số bản ghi cần bỏ qua trong SQL

    let total = sqlx::query_scalar::<_, i64>( // [M] Đếm tổng số task thỏa điều kiện lọc của user
        "SELECT COUNT(*) FROM tasks WHERE user_id = ?1 AND (?2 IS NULL OR completed = ?2)", // [M] Nếu ?2 là NULL thì bỏ qua lọc completed
    )
    .bind(user_id) // [M] Gán tham số ?1
    .bind(params.completed) // [M] Gán tham số ?2 (None -> NULL)
    .fetch_one(&pool) // [M] Lấy tổng số dòng
    .await?; // [M] Bắt lỗi DB

    let items = sqlx::query_as::<_, Task>( // [M] Truy vấn dữ liệu của đúng trang hiện tại
        "SELECT id, title, completed, attachment_path FROM tasks WHERE user_id = ?1 AND (?2 IS NULL OR completed = ?2) ORDER BY id DESC LIMIT ?3 OFFSET ?4", // [M] Kết hợp lọc + LIMIT + OFFSET
    )
    .bind(user_id) // [M] Gán ?1 (user_id)
    .bind(params.completed) // [M] Gán ?2 (completed)
    .bind(limit) // [M] Gán ?3 (số lượng lấy)
    .bind(offset) // [M] Gán ?4 (vị trí bắt đầu)
    .fetch_all(&pool) // [M] Lấy danh sách task của trang
    .await?; // [M] Bắt lỗi DB

    Ok(Json(PaginatedTasks { // [M] Đóng gói kết quả phân trang trả về JSON
        page,
        limit,
        total,
        items,
    }))
}

async fn get_task(
    State(pool): State<SqlitePool>,
    Extension(user_id): Extension<i64>,
    Path(id): Path<i64>,
) -> Result<Json<Task>, AppError> {
    let task = sqlx::query_as::<_, Task>(
        "SELECT id, title, completed, attachment_path FROM tasks WHERE id = ? AND user_id = ?", // [M] Lấy thêm attachment_path
    )
    .bind(id)
    .bind(user_id)
    .fetch_optional(&pool)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("Khong tim thay task id = {}", id)))?;

    Ok(Json(task))
}

async fn update_task(
    State(pool): State<SqlitePool>,
    Extension(user_id): Extension<i64>,
    Path(id): Path<i64>,
    Json(payload): Json<UpdateTaskReq>,
) -> Result<Json<Task>, AppError> {
    let clean_title = match payload.title {
        Some(t) => {
            let trimmed = t.trim().to_string();
            if trimmed.is_empty() {
                return Err(AppError::BadRequest("Title khong duoc de trong".into()));
            }
            Some(trimmed)
        }
        None => None,
    };

    let task = sqlx::query_as::<_, Task>(
        "UPDATE tasks SET title = COALESCE(?, title), completed = COALESCE(?, completed) WHERE id = ? AND user_id = ? RETURNING id, title, completed, attachment_path", // [M] Trả thêm attachment_path
    )
    .bind(clean_title)
    .bind(payload.completed)
    .bind(id)
    .bind(user_id)
    .fetch_optional(&pool)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("Khong tim thay task id = {}", id)))?;

    Ok(Json(task))
}

async fn delete_task(
    State(pool): State<SqlitePool>,
    Extension(user_id): Extension<i64>,
    Path(id): Path<i64>,
) -> Result<StatusCode, AppError> {
    let res = sqlx::query("DELETE FROM tasks WHERE id = ? AND user_id = ?")
        .bind(id)
        .bind(user_id)
        .execute(&pool)
        .await?;

    if res.rows_affected() == 0 {
        return Err(AppError::NotFound(format!("Khong tim thay task id = {}", id)));
    }

    Ok(StatusCode::NO_CONTENT)
}

async fn upload_attachment( // [M] Handler POST /tasks/{id}/upload - Stream file trực tiếp xuống ổ đĩa
    State(pool): State<SqlitePool>, // [M] Lấy pool kết nối SQLite
    Extension(user_id): Extension<i64>, // [M] Lấy user_id đang đăng nhập
    Path(id): Path<i64>, // [M] Lấy id của task cần đính kèm file
    mut multipart: Multipart, // [M] Bộ đọc luồng dữ liệu multipart/form-data
) -> Result<impl IntoResponse, AppError> { // [M] Trả về thông tin file đã lưu hoặc lỗi AppError
    let exists = sqlx::query_scalar::<_, i64>( // [M] Kiểm tra task có tồn tại và thuộc về user này không
        "SELECT id FROM tasks WHERE id = ? AND user_id = ?", // [M] Ngăn user upload vào task của người khác
    )
    .bind(id) // [M] Gán task id
    .bind(user_id) // [M] Gán user_id
    .fetch_optional(&pool) // [M] Trả về None nếu không tìm thấy
    .await?; // [M] Bắt lỗi DB

    if exists.is_none() { // [M] Nếu task không tồn tại hoặc sai chủ sở hữu
        return Err(AppError::NotFound(format!("Khong tim thay task id = {}", id))); // [M] Trả lỗi 404
    }

    fs::create_dir_all("uploads").await?; // [M] Tự động tạo thư mục uploads/ nếu chưa có

    while let Some(mut field) = multipart // [M] Duyệt qua từng trường dữ liệu trong form upload
        .next_field()
        .await
        .map_err(|e| AppError::BadRequest(format!("Loi doc multipart: {}", e)))?
    {
        if let Some(raw_name) = field.file_name().map(|s| s.to_string()) { // [M] Chỉ xử lý field nào có đính kèm tên file
            let safe_name = StdPath::new(&raw_name) // [M] Lọc lấy tên file thuần túy, loại bỏ ../ chống Path Traversal
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("file.bin"); // [M] Tên dự phòng nếu tên gốc không hợp lệ

            let save_path = format!("uploads/task_{}_{}", id, safe_name); // [M] Tạo đường dẫn lưu file gắn kèm task id
            let mut file = File::create(&save_path).await?; // [M] Mở file đích trên đĩa để sẵn sàng ghi stream
            let mut total_bytes: u64 = 0; // [M] Biến đếm tổng số byte đã nhận

            while let Some(chunk) = field // [M] Đọc từng mảnh nhỏ (chunk) từ mạng thay vì nạp cả file vào RAM
                .chunk()
                .await
                .map_err(|e| AppError::BadRequest(format!("Loi nhan du lieu file: {}", e)))?
            {
                total_bytes += chunk.len() as u64; // [M] Cộng dồn kích thước mảnh vừa nhận
                file.write_all(&chunk).await?; // [M] Ghi ngay mảnh byte xuống ổ đĩa và giải phóng RAM
            }
            file.flush().await?; // [M] Đảm bảo toàn bộ dữ liệu đệm được đẩy hết xuống đĩa

            sqlx::query("UPDATE tasks SET attachment_path = ? WHERE id = ? AND user_id = ?") // [M] Lưu đường dẫn file vào DB
                .bind(&save_path) // [M] Gán đường dẫn file
                .bind(id) // [M] Gán task id
                .bind(user_id) // [M] Gán user_id
                .execute(&pool) // [M] Cập nhật bản ghi task
                .await?; // [M] Bắt lỗi DB

            return Ok(Json(json!({ // [M] Trả về 200 OK kèm đường dẫn và dung lượng file đã lưu
                "task_id": id,
                "file_path": save_path,
                "size_bytes": total_bytes
            })));
        }
    }

    Err(AppError::BadRequest("Khong tim thay file trong request".into())) // [M] Báo lỗi 400 nếu client quên gửi file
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
        CREATE TABLE IF NOT EXISTS users (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            username TEXT NOT NULL UNIQUE,
            password_hash TEXT NOT NULL
        )
        "#,
    )
    .execute(&pool)
    .await
    .expect("Khong tao duoc bang users");

    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS tasks (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            user_id INTEGER NOT NULL DEFAULT 1,
            title TEXT NOT NULL,
            completed BOOLEAN NOT NULL DEFAULT 0,
            attachment_path TEXT
        )
        "#,
    )
    .execute(&pool)
    .await
    .expect("Khong tao duoc bang tasks");

    sqlx::query("ALTER TABLE tasks ADD COLUMN user_id INTEGER NOT NULL DEFAULT 1")
        .execute(&pool)
        .await
        .ok();

    sqlx::query("ALTER TABLE tasks ADD COLUMN attachment_path TEXT") // [M] Bổ sung cột attachment_path nếu dùng lại file tasks.db cũ
        .execute(&pool) // [M] Thực thi cập nhật bảng
        .await // [M] Chờ kết quả
        .ok(); // [M] Bỏ qua nếu cột đã tồn tại

    let protected_routes = Router::new()
        .route("/tasks", get(list_tasks).post(create_task))
        .route("/tasks/{id}", get(get_task).patch(update_task).delete(delete_task))
        .route("/tasks/{id}/upload", post(upload_attachment)) // [M] Đăng ký route upload file đính kèm cho từng task
        .route_layer(middleware::from_fn(auth_middleware));

    let app = Router::new()
        .route("/auth/register", post(register))
        .route("/auth/login", post(login))
        .merge(protected_routes)
        .with_state(pool);

    let listener = TcpListener::bind("127.0.0.1:3000").await.unwrap();
    println!("Task API dang chay tai http://127.0.0.1:3000");
    axum::serve(listener, app).await.unwrap();
}

// . Chạy và kiểm tra Phân trang, Lọc & Stream Upload
// Terminal 1:

// PowerShell


// cargo run
// Terminal 2:

// PowerShell


// # 1. Đăng nhập lấy token
// $res = Invoke-RestMethod -Uri "http://127.0.0.1:3000/auth/login" -Method Post -ContentType "application/json" -Body '{"username": "phong", "password": "password123"}'
// $token = $res.token
// $headers = @{ Authorization = "Bearer $token" }

// # 2. Tạo thêm vài task để test phân trang và lọc
// Invoke-RestMethod -Uri "http://127.0.0.1:3000/tasks" -Method Post -Headers $headers -ContentType "application/json" -Body '{"title": "Task so 2"}'
// Invoke-RestMethod -Uri "http://127.0.0.1:3000/tasks" -Method Post -Headers $headers -ContentType "application/json" -Body '{"title": "Task so 3"}'

// # 3. Test phân trang (trang 1, mỗi trang 2 task) và lọc task chưa xong (?completed=false)
// Invoke-RestMethod -Uri "http://127.0.0.1:3000/tasks?page=1&limit=2&completed=false" -Method Get -Headers $headers

// # 4. Test Upload file (đính kèm chính file Cargo.toml lên task id = 1)
// curl.exe -X POST "http://127.0.0.1:3000/tasks/1/upload" -H "Authorization: Bearer $token" -F "file=@
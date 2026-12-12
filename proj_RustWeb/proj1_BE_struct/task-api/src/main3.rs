// Sang Bước 3: Đăng ký, Đăng nhập & Middleware xác thực JWT (mỗi user chỉ xem và thao tác được task của chính mình).

use argon2::{ // [M] Nhập các công cụ băm và xác minh mật khẩu của Argon2
    password_hash::{rand_core::OsRng, PasswordHash, PasswordHasher, PasswordVerifier, SaltString}, // [M] Sinh muối ngẫu nhiên và xử lý chuỗi hash
    Argon2, // [M] Thuật toán băm Argon2 mặc định
};
use axum::{
    extract::{Path, Request, State}, // [M] Thêm Request để middleware đọc header Authorization
    http::{header, StatusCode}, // [M] Thêm header để lấy tên chuẩn header::AUTHORIZATION
    middleware::{self, Next}, // [M] Công cụ tạo middleware chặn request kiểm tra JWT
    response::{IntoResponse, Response},
    routing::{get, post}, // [M] Thêm post cho route đăng ký và đăng nhập
    Extension, Json, Router, // [M] Thêm Extension để truyền user_id từ middleware vào handler
};
use jsonwebtoken::{decode, encode, DecodingKey, EncodingKey, Header, Validation}; // [M] Hàm ký và giải mã JWT
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{sqlite::SqlitePoolOptions, FromRow, SqlitePool};
use std::time::{SystemTime, UNIX_EPOCH}; // [M] Lấy thời gian hệ thống để tính hạn dùng (exp) của JWT
use tokio::net::TcpListener;

const JWT_SECRET: &[u8] = b"super-secret-key-change-me"; // [M] Khóa bí mật dùng để ký và kiểm tra chữ ký JWT

enum AppError {
    BadRequest(String),
    Unauthorized(String), // [M] Lỗi chưa đăng nhập hoặc token không hợp lệ (HTTP 401)
    NotFound(String),
    DbError(sqlx::Error),
}

impl From<sqlx::Error> for AppError {
    fn from(err: sqlx::Error) -> Self {
        AppError::DbError(err)
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        let (status, message) = match self {
            AppError::BadRequest(msg) => (StatusCode::BAD_REQUEST, msg),
            AppError::Unauthorized(msg) => (StatusCode::UNAUTHORIZED, msg), // [M] Trả mã 401 kèm lý do
            AppError::NotFound(msg) => (StatusCode::NOT_FOUND, msg),
            AppError::DbError(e) => (StatusCode::INTERNAL_SERVER_ERROR, format!("Loi DB: {}", e)),
        };
        (status, Json(json!({ "error": message }))).into_response()
    }
}

#[derive(Debug, FromRow)] // [M] Struct ánh xạ bản ghi người dùng từ bảng users
struct UserRow { // [M] Dùng nội bộ để kiểm tra đăng nhập
    id: i64, // [M] ID duy nhất của user
    username: String, // [M] Tên đăng nhập
    password_hash: String, // [M] Chuỗi mật khẩu đã băm bằng Argon2
}

#[derive(Debug, Deserialize)] // [M] Dữ liệu JSON client gửi lên khi đăng ký / đăng nhập
struct AuthReq { // [M] Dùng chung cho cả /auth/register và /auth/login
    username: String, // [M] Tên tài khoản
    password: String, // [M] Mật khẩu thô
}

#[derive(Debug, Serialize, Deserialize)] // [M] Nội dung dữ liệu (payload) nằm bên trong JWT
struct Claims { // [M] Thông tin định danh user được mã hóa vào token
    sub: i64, // [M] Subject: lưu user_id của người dùng
    username: String, // [M] Lưu kèm username để tiện tra cứu
    exp: usize, // [M] Expiration: mốc thời gian hết hạn của token (Unix timestamp)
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

#[derive(Debug, Deserialize)]
struct UpdateTaskReq {
    title: Option<String>,
    completed: Option<bool>,
}

async fn register( // [M] Handler POST /auth/register - Đăng ký tài khoản mới
    State(pool): State<SqlitePool>, // [M] Lấy pool kết nối SQLite
    Json(payload): Json<AuthReq>, // [M] Parse username và password từ body JSON
) -> Result<impl IntoResponse, AppError> { // [M] Trả về 201 Created hoặc lỗi AppError
    let username = payload.username.trim(); // [M] Cắt khoảng trắng thừa ở username
    if username.is_empty() || payload.password.len() < 6 { // [M] Kiểm tra điều kiện tối thiểu của tài khoản
        return Err(AppError::BadRequest( // [M] Báo lỗi 400 nếu không đạt yêu cầu
            "Username khong duoc trong va password phai >= 6 ky tu".into(),
        ));
    }

    let salt = SaltString::generate(&mut OsRng); // [M] Tạo chuỗi muối ngẫu nhiên an toàn cho mỗi user
    let password_hash = Argon2::default() // [M] Khởi tạo bộ băm Argon2 mặc định
        .hash_password(payload.password.as_bytes(), &salt) // [M] Băm mật khẩu kèm muối
        .map_err(|_| AppError::BadRequest("Khong the ma hoa mat khau".into()))? // [M] Xử lý nếu lỗi băm
        .to_string(); // [M] Chuyển kết quả băm thành chuỗi chuẩn PHC để lưu DB

    let res = sqlx::query_scalar::<_, i64>( // [M] Chèn user mới và lấy về cột id vừa tạo
        "INSERT INTO users (username, password_hash) VALUES (?, ?) RETURNING id", // [M] Câu SQL tạo user
    )
    .bind(username) // [M] Gán username
    .bind(&password_hash) // [M] Gán mật khẩu đã băm (tuyệt đối không lưu mật khẩu thô)
    .fetch_one(&pool) // [M] Thực thi truy vấn
    .await; // [M] Chờ kết quả từ SQLite

    let user_id = match res { // [M] Kiểm tra kết quả chèn user
        Ok(id) => id, // [M] Thành công: lấy user_id mới
        Err(sqlx::Error::Database(e)) if e.is_unique_violation() => { // [M] Bắt lỗi trùng username (UNIQUE)
            return Err(AppError::BadRequest("Username da ton tai".into())); // [M] Trả về lỗi 400 rõ ràng
        }
        Err(e) => return Err(AppError::DbError(e)), // [M] Các lỗi DB khác đẩy về 500
    };

    Ok(( // [M] Trả về 201 Created kèm thông tin user vừa tạo
        StatusCode::CREATED,
        Json(json!({ "id": user_id, "username": username })),
    ))
}

async fn login( // [M] Handler POST /auth/login - Đăng nhập và cấp JWT
    State(pool): State<SqlitePool>, // [M] Lấy pool kết nối SQLite
    Json(payload): Json<AuthReq>, // [M] Đọc username và password gửi lên
) -> Result<impl IntoResponse, AppError> { // [M] Trả về chuỗi JWT hoặc lỗi 401
    let user = sqlx::query_as::<_, UserRow>( // [M] Tìm user trong database theo username
        "SELECT id, username, password_hash FROM users WHERE username = ?", // [M] Câu SQL tìm tài khoản
    )
    .bind(payload.username.trim()) // [M] Gán username đã cắt khoảng trắng
    .fetch_optional(&pool) // [M] Trả về None nếu không tồn tại username này
    .await? // [M] Bắt lỗi DB nếu có
    .ok_or_else(|| AppError::Unauthorized("Sai username hoac password".into()))?; // [M] Không thấy user -> 401

    let parsed_hash = PasswordHash::new(&user.password_hash) // [M] Parse chuỗi hash lưu trong DB
        .map_err(|_| AppError::Unauthorized("Du lieu mat khau loi".into()))?; // [M] Báo lỗi nếu chuỗi hash hỏng

    Argon2::default() // [M] Dùng Argon2 kiểm tra mật khẩu thô có khớp với hash trong DB không
        .verify_password(payload.password.as_bytes(), &parsed_hash) // [M] So khớp mật khẩu
        .map_err(|_| AppError::Unauthorized("Sai username hoac password".into()))?; // [M] Sai mật khẩu -> 401

    let exp = SystemTime::now() // [M] Lấy thời điểm hiện tại
        .duration_since(UNIX_EPOCH) // [M] Tính số giây tính từ năm 1970
        .unwrap()
        .as_secs() as usize
        + 24 * 3600; // [M] Token có hiệu lực trong 24 giờ (86400 giây)

    let claims = Claims { // [M] Đóng gói thông tin user vào Claims
        sub: user.id, // [M] Gắn user_id vào trường sub
        username: user.username, // [M] Gắn username
        exp, // [M] Gắn thời điểm hết hạn
    };

    let token = encode( // [M] Ký và mã hóa Claims thành chuỗi JWT hoàn chỉnh
        &Header::default(), // [M] Dùng thuật toán ký mặc định HS256
        &claims, // [M] Dữ liệu payload
        &EncodingKey::from_secret(JWT_SECRET), // [M] Ký bằng khóa bí mật JWT_SECRET
    )
    .map_err(|_| AppError::Unauthorized("Khong tao duoc token".into()))?; // [M] Xử lý lỗi nếu ký thất bại

    Ok(Json(json!({ "token": token }))) // [M] Trả về JSON chứa token cho client
}

async fn auth_middleware(mut req: Request, next: Next) -> Result<Response, AppError> { // [M] Middleware kiểm tra JWT
    let auth_header = req // [M] Đọc header Authorization từ request
        .headers()
        .get(header::AUTHORIZATION) // [M] Lấy giá trị header Authorization
        .and_then(|v| v.to_str().ok()) // [M] Chuyển sang &str
        .ok_or_else(|| AppError::Unauthorized("Thieu header Authorization".into()))?; // [M] Thiếu header -> chặn 401

    let token = auth_header // [M] Tách lấy phần token phía sau tiền tố "Bearer "
        .strip_prefix("Bearer ") // [M] Cắt bỏ chữ "Bearer "
        .ok_or_else(|| AppError::Unauthorized("Sai dinh dang Bearer token".into()))?; // [M] Sai định dạng -> chặn 401

    let token_data = decode::<Claims>( // [M] Giải mã và kiểm tra chữ ký + hạn dùng của JWT
        token,
        &DecodingKey::from_secret(JWT_SECRET), // [M] Giải mã bằng đúng khóa bí mật đã ký
        &Validation::default(), // [M] Tự động kiểm tra chữ ký và thời hạn exp
    )
    .map_err(|_| AppError::Unauthorized("Token khong hop le hoac da het han".into()))?; // [M] Token giả/hết hạn -> 401

    req.extensions_mut().insert(token_data.claims.sub); // [M] Gắn user_id vào request để các handler phía sau dùng
    Ok(next.run(req).await) // [M] Cho phép request đi tiếp vào handler
}

async fn create_task(
    State(pool): State<SqlitePool>,
    Extension(user_id): Extension<i64>, // [M] Lấy user_id của người đang đăng nhập từ middleware
    Json(payload): Json<CreateTaskReq>,
) -> Result<impl IntoResponse, AppError> {
    let title = payload.title.trim();
    if title.is_empty() {
        return Err(AppError::BadRequest("Title khong duoc de trong".into()));
    }

    let task = sqlx::query_as::<_, Task>(
        "INSERT INTO tasks (user_id, title, completed) VALUES (?, ?, 0) RETURNING id, title, completed", // [M] Lưu kèm user_id sở hữu task
    )
    .bind(user_id) // [M] Gán user_id vào cột user_id
    .bind(title)
    .fetch_one(&pool)
    .await?;

    Ok((StatusCode::CREATED, Json(task)))
}

async fn list_tasks(
    State(pool): State<SqlitePool>,
    Extension(user_id): Extension<i64>, // [M] Lấy user_id hiện tại
) -> Result<Json<Vec<Task>>, AppError> {
    let tasks = sqlx::query_as::<_, Task>(
        "SELECT id, title, completed FROM tasks WHERE user_id = ? ORDER BY id DESC", // [M] Chỉ lấy các task thuộc về user này
    )
    .bind(user_id) // [M] Lọc theo user_id
    .fetch_all(&pool)
    .await?;

    Ok(Json(tasks))
}

async fn get_task(
    State(pool): State<SqlitePool>,
    Extension(user_id): Extension<i64>, // [M] Lấy user_id hiện tại
    Path(id): Path<i64>,
) -> Result<Json<Task>, AppError> {
    let task = sqlx::query_as::<_, Task>(
        "SELECT id, title, completed FROM tasks WHERE id = ? AND user_id = ?", // [M] Chỉ cho xem nếu đúng chủ sở hữu
    )
    .bind(id)
    .bind(user_id) // [M] Ràng buộc điều kiện user_id
    .fetch_optional(&pool)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("Khong tim thay task id = {}", id)))?;

    Ok(Json(task))
}

async fn update_task(
    State(pool): State<SqlitePool>,
    Extension(user_id): Extension<i64>, // [M] Lấy user_id hiện tại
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
        "UPDATE tasks SET title = COALESCE(?, title), completed = COALESCE(?, completed) WHERE id = ? AND user_id = ? RETURNING id, title, completed", // [M] Chỉ cho sửa task của chính mình
    )
    .bind(clean_title)
    .bind(payload.completed)
    .bind(id)
    .bind(user_id) // [M] Ràng buộc điều kiện user_id
    .fetch_optional(&pool)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("Khong tim thay task id = {}", id)))?;

    Ok(Json(task))
}

async fn delete_task(
    State(pool): State<SqlitePool>,
    Extension(user_id): Extension<i64>, // [M] Lấy user_id hiện tại
    Path(id): Path<i64>,
) -> Result<StatusCode, AppError> {
    let res = sqlx::query("DELETE FROM tasks WHERE id = ? AND user_id = ?") // [M] Chỉ cho xóa task của chính mình
        .bind(id)
        .bind(user_id) // [M] Ràng buộc điều kiện user_id
        .execute(&pool)
        .await?;

    if res.rows_affected() == 0 {
        return Err(AppError::NotFound(format!("Khong tim thay task id = {}", id)));
    }

    Ok(StatusCode::NO_CONTENT)
}

#[tokio::main]
async fn main() {
    let pool = SqlitePoolOptions::new()
        .max_connections(5)
        .connect("sqlite:tasks.db?mode=rwc")
        .await
        .expect("Khong ket noi duoc SQLite");

    sqlx::query( // [M] Tạo bảng users lưu thông tin đăng nhập
        r#"
        CREATE TABLE IF NOT EXISTS users (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            username TEXT NOT NULL UNIQUE,
            password_hash TEXT NOT NULL
        )
        "#, // [M] Cột username có ràng buộc UNIQUE để không trùng tài khoản
    )
    .execute(&pool) // [M] Chạy lệnh tạo bảng users
    .await // [M] Chờ tạo xong
    .expect("Khong tao duoc bang users"); // [M] Dừng nếu lỗi tạo bảng

    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS tasks (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            user_id INTEGER NOT NULL DEFAULT 1,
            title TEXT NOT NULL,
            completed BOOLEAN NOT NULL DEFAULT 0
        )
        "#,
    )
    .execute(&pool)
    .await
    .expect("Khong tao duoc bang tasks");

    sqlx::query("ALTER TABLE tasks ADD COLUMN user_id INTEGER NOT NULL DEFAULT 1") // [M] Bổ sung cột user_id nếu dùng lại file tasks.db cũ
        .execute(&pool) // [M] Thực thi cập nhật cấu trúc bảng
        .await // [M] Chờ kết quả
        .ok(); // [M] Bỏ qua nếu cột user_id đã tồn tại

    let protected_routes = Router::new() // [M] Nhóm các route bắt buộc phải có JWT hợp lệ
        .route("/tasks", get(list_tasks).post(create_task)) // [M] Route danh sách và tạo task
        .route("/tasks/{id}", get(get_task).patch(update_task).delete(delete_task)) // [M] Route thao tác task theo id
        .route_layer(middleware::from_fn(auth_middleware)); // [M] Áp dụng auth_middleware cho toàn bộ nhóm này

    let app = Router::new()
        .route("/auth/register", post(register)) // [M] Route đăng ký công khai (không cần token)
        .route("/auth/login", post(login)) // [M] Route đăng nhập công khai (không cần token)
        .merge(protected_routes) // [M] Gộp nhóm route được bảo vệ vào Router chính
        .with_state(pool);

    let listener = TcpListener::bind("127.0.0.1:3000").await.unwrap();
    println!("Task API dang chay tai http://127.0.0.1:3000");
    axum::serve(listener, app).await.unwrap();
}

// 3. Chạy và kiểm tra luồng JWT Auth
// Terminal 1:

// PowerShell


// cargo run
// Terminal 2:

// PowerShell


// # 1. Đăng ký tài khoản mới
// Invoke-RestMethod -Uri "http://127.0.0.1:3000/auth/register" -Method Post -ContentType "application/json" -Body '{"username": "phong", "password": "password123"}'

// # 2. Đăng nhập và lưu JWT vào biến $token
// $res = Invoke-RestMethod -Uri "http://127.0.0.1:3000/auth/login" -Method Post -ContentType "application/json" -Body '{"username": "phong", "password": "password123"}'
// $token = $res.token
// Write-Host "JWT Token: $token"

// # 3. Thử gọi /tasks KHÔNG gửi token -> bị chặn 401 Unauthorized
// curl.exe -i http://127.0.0.1:3000/tasks

// # 4. Tạo task mới và lấy danh sách CÓ gửi Bearer token
// $headers = @{ Authorization = "Bearer $token" }
// Invoke-RestMethod -Uri "http://127.0.0.1:3000/tasks" -Method Post -Headers $headers -ContentType "application/json" -Body '{"title": "Bao ve API bang JWT"}'
// Invoke-RestMethod -Uri "http://127.0.0.1:3000/tasks" -Method Get -Headers $headers
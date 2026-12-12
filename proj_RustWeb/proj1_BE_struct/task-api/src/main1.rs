use axum::{ // Nhập các thành phần cốt lõi từ framework web Axum
    extract::State, // Bộ trích xuất dữ liệu dùng chung (pool kết nối DB)
    http::StatusCode, // Các mã trạng thái HTTP (200, 201, 400, 500...)
    response::IntoResponse, // Trait giúp chuyển đổi kiểu trả về thành HTTP Response
    routing::get, // Hàm định nghĩa route xử lý phương thức HTTP GET
    Json, Router, // Json để parse/trả dữ liệu JSON; Router để định tuyến URL
};
use serde::{Deserialize, Serialize}; // Macro chuyển đổi struct Rust <-> chuỗi JSON
use sqlx::{sqlite::SqlitePoolOptions, FromRow, SqlitePool}; // Công cụ kết nối & ánh xạ dữ liệu SQLite
use tokio::net::TcpListener; // Lắng nghe kết nối TCP bất đồng bộ của Tokio

#[derive(Debug, Serialize, FromRow)] // Sinh tự động: in debug, chuyển sang JSON, và đọc từ dòng SQLite
struct Task { // Định nghĩa cấu trúc dữ liệu của một công việc (Task)
    id: i64, // Khóa chính tự tăng trong SQLite (kiểu số nguyên 64-bit)
    title: String, // Tiêu đề nội dung công việc
    completed: bool, // Trạng thái hoàn thành (true/false)
}

#[derive(Debug, Deserialize)] // Sinh tự động: in debug và đọc dữ liệu từ JSON client gửi lên
struct CreateTaskReq { // Cấu trúc dữ liệu đầu vào khi tạo mới một Task
    title: String, // Chỉ yêu cầu client gửi lên trường title
}

async fn create_task( // Handler xử lý request POST /tasks
    State(pool): State<SqlitePool>, // Lấy pool kết nối SQLite từ State của Axum
    Json(payload): Json<CreateTaskReq>, // Tự động parse body JSON thành struct CreateTaskReq
) -> impl IntoResponse { // Trả về bất kỳ kiểu nào implement IntoResponse
    let title = payload.title.trim(); // Cắt bỏ khoảng trắng thừa ở đầu và cuối chuỗi title
    if title.is_empty() { // Kiểm tra nếu title rỗng sau khi cắt khoảng trắng
        return (StatusCode::BAD_REQUEST, "Title khong duoc de trong").into_response(); // Trả lỗi 400 Bad Request
    }

    let res = sqlx::query_as::<_, Task>( // Thực thi câu SQL và ánh xạ kết quả thẳng vào struct Task
        "INSERT INTO tasks (title, completed) VALUES (?, 0) RETURNING id, title, completed", // Chèn dòng mới và trả về ngay dữ liệu vừa tạo
    )
    .bind(title) // Gán an toàn giá trị biến title vào dấu `?` (chống SQL Injection)
    .fetch_one(&pool) // Thực thi qua pool kết nối và lấy về đúng 1 bản ghi
    .await; // Chờ kết quả bất đồng bộ từ database

    match res { // Kiểm tra kết quả truy vấn database
        Ok(task) => (StatusCode::CREATED, Json(task)).into_response(), // Thành công: trả mã 201 Created kèm JSON của task mới
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, format!("Loi DB: {}", e)).into_response(), // Lỗi DB: trả mã 500 kèm thông báo
    }
}

async fn list_tasks(State(pool): State<SqlitePool>) -> impl IntoResponse { // Handler xử lý request GET /tasks
    let res = sqlx::query_as::<_, Task>( // Thực thi câu SELECT và ánh xạ từng dòng sang struct Task
        "SELECT id, title, completed FROM tasks ORDER BY id DESC", // Lấy tất cả task, sắp xếp mới nhất lên đầu
    )
    .fetch_all(&pool) // Thực thi và gom toàn bộ các dòng kết quả thành Vec<Task>
    .await; // Chờ kết quả bất đồng bộ

    match res { // Kiểm tra kết quả truy vấn
        Ok(tasks) => (StatusCode::OK, Json(tasks)).into_response(), // Thành công: trả mã 200 OK kèm mảng JSON các task
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, format!("Loi DB: {}", e)).into_response(), // Lỗi DB: trả mã 500
    }
}

#[tokio::main] // Macro khởi tạo runtime bất đồng bộ Tokio cho hàm main
async fn main() { // Điểm khởi chạy chính của chương trình
    let pool = SqlitePoolOptions::new() // Khởi tạo cấu hình pool kết nối SQLite
        .max_connections(5) // Giới hạn tối đa 5 kết nối mở đồng thời tới file SQLite
        .connect("sqlite:tasks.db?mode=rwc") // Kết nối file tasks.db; mode=rwc tự tạo file nếu chưa có
        .await // Chờ khởi tạo kết nối hoàn tất
        .expect("Khong ket noi duoc SQLite"); // Dừng chương trình ngay nếu không mở được DB

    sqlx::query( // Tạo câu lệnh SQL thuần (không cần map ra struct)
        r#"
        CREATE TABLE IF NOT EXISTS tasks (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            title TEXT NOT NULL,
            completed BOOLEAN NOT NULL DEFAULT 0
        )
        "#, // Tạo bảng tasks nếu chưa tồn tại với 3 cột: id, title, completed
    )
    .execute(&pool) // Thực thi câu lệnh tạo bảng trên pool kết nối
    .await // Chờ tạo bảng xong
    .expect("Khong tao duoc bang tasks"); // Dừng chương trình nếu lỗi tạo bảng

    let app = Router::new() // Khởi tạo bộ định tuyến Router của Axum
        .route("/tasks", get(list_tasks).post(create_task)) // Gắn GET /tasks -> list_tasks và POST /tasks -> create_task
        .with_state(pool); // Cấp pool kết nối DB cho toàn bộ các route trong Router

    let listener = TcpListener::bind("127.0.0.1:3000").await.unwrap(); // Mở cổng TCP 3000 trên localhost
    println!("Task API dang chay tai http://127.0.0.1:3000"); // In thông báo địa chỉ server ra terminal
    axum::serve(listener, app).await.unwrap(); // Bắt đầu chạy HTTP server phục vụ các request
}

// 4. Chạy và kiểm tra
// Terminal 1:

// PowerShell


// cargo run
// Terminal 2 (dùng Invoke-RestMethod của PowerShell để gửi JSON gọn hơn curl.exe):

// PowerShell


// # 1. Tạo 2 task mới
// Invoke-RestMethod -Uri "http://127.0.0.1:3000/tasks" -Method Post -ContentType "application/json" -Body '{"title": "Hoc Axum va SQLx"}'
// Invoke-RestMethod -Uri "http://127.0.0.1:3000/tasks" -Method Post -ContentType "application/json" -Body '{"title": "Viet JWT Auth"}'

// # 2. Lấy danh sách task
// Invoke-RestMethod -Uri "http://127.0.0.1:3000/tasks" -Method Get
// Chạy xong thấy trả về dữ liệu và xuất hiện file tasks.db trong thư mục dự án là xong Bước 1.
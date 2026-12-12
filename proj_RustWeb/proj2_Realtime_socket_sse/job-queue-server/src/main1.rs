use axum::{
    // Nhập các thành phần cốt lõi của Axum
    extract::State,         // Bộ trích xuất pool kết nối SQLite dùng chung
    http::StatusCode,       // Mã trạng thái HTTP (200, 201, 400, 500)
    response::IntoResponse, // Trait chuyển kiểu trả về thành HTTP Response
    routing::get,           // Định tuyến HTTP GET (kèm .post() trên cùng path)
    Json,
    Router, // Json để đọc/trả JSON; Router để ánh xạ URL
};
use serde::{Deserialize, Serialize}; // Macro tự sinh chuyển đổi struct <-> JSON
use serde_json::{json, Value}; // json! tạo object lỗi; Value chứa JSON tùy ý cho payload
use sqlx::{sqlite::SqlitePoolOptions, FromRow, SqlitePool}; // Pool kết nối và ánh xạ dòng SQLite
use std::time::{SystemTime, UNIX_EPOCH}; // Lấy dấu thời gian Unix (giây)
use tokio::net::TcpListener; // Lắng nghe kết nối TCP bất đồng bộ


#[derive(Debug, Serialize, FromRow)] // Hỗ trợ in debug, xuất JSON và đọc từ dòng SQLite
struct Job { // Đại diện cho 1 bản ghi tác vụ trong hàng đợi
    id: i64, // Mã định danh tự tăng của job
    job_type: String, // Loại tác vụ (vd: "run_backup", "sync_repo")
    payload: String, // Dữ liệu tham số dạng chuỗi JSON
    status: String, // Trạng thái vòng đời (khởi đầu là "pending")
    attempts: i64, // Số lần Worker đã nhận xử lý job này
    max_attempts: i64, // Số lần thử tối đa trước khi dừng hẳn
    created_at: i64, // Mốc thời gian tạo job (Unix timestamp tính bằng giây)
}

#[derive(Debug, Deserialize)] // Đọc JSON body client gửi lên khi đẩy job mới
struct EnqueueReq { // Cấu trúc yêu cầu POST /jobs
    job_type: String, // Tên loại tác vụ bắt buộc
    payload: Value, // Dữ liệu JSON bất kỳ truyền cho Worker
    max_attempts: Option<i64>, // Số lần thử lại tùy chọn (mặc định 3 nếu bỏ trống)
}

fn now_unix() -> i64 { // Hàm tiện ích lấy thời gian hiện tại theo giây
    SystemTime::now() // Đọc đồng hồ hệ thống
        .duration_since(UNIX_EPOCH) // Tính khoảng thời gian từ 01/01/1970
        .map(|d| d.as_secs() as i64) // Đổi sang số nguyên 64-bit khớp cột INTEGER SQLite
        .unwrap_or(0) // Trả về 0 nếu đồng hồ hệ thống bị lệch ngược
}

async fn enqueue_job( // Handler POST /jobs - thêm tác vụ mới vào hàng đợi
    State(pool): State<SqlitePool>, // Lấy pool kết nối SQLite từ Router State
    Json(req): Json<EnqueueReq>, // Parse JSON body thành struct EnqueueReq
) -> impl IntoResponse { // Trả về HTTP Response dạng JSON
    let job_type = req.job_type.trim(); // Cắt khoảng trắng thừa ở hai đầu job_type
    if job_type.is_empty() { // Từ chối nếu client gửi job_type rỗng
        return ( // Trả mã 400 kèm thông báo lỗi JSON
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "job_type khong duoc de trong" })),
        )
            .into_response();
    }

    let max_attempts = req.max_attempts.unwrap_or(3).clamp(1, 10); // Mặc định 3 lần, giới hạn trong khoảng 1..=10
    let payload_text = req.payload.to_string(); // Chuyển JSON Value thành chuỗi để lưu cột TEXT
    let created_at = now_unix(); // Ghi lại mốc thời gian đưa job vào hàng đợi

    let res = sqlx::query_as::<_, Job>( // Chèn dòng mới và lấy lại bản ghi vừa tạo
        "INSERT INTO jobs (job_type, payload, status, attempts, max_attempts, created_at) VALUES (?, ?, 'pending', 0, ?, ?) RETURNING id, job_type, payload, status, attempts, max_attempts, created_at", // Câu SQL chèn job ở trạng thái pending
    )
    .bind(job_type) // Gán tham số ? thứ 1 (job_type)
    .bind(&payload_text) // Gán tham số ? thứ 2 (payload)
    .bind(max_attempts) // Gán tham số ? thứ 3 (max_attempts)
    .bind(created_at) // Gán tham số ? thứ 4 (created_at)
    .fetch_one(&pool) // Chạy truy vấn và nhận về đúng 1 struct Job
    .await; // Chờ kết quả bất đồng bộ từ SQLite

    match res { // Phân nhánh kết quả lưu database
        Ok(job) => (StatusCode::CREATED, Json(job)).into_response(), // Thành công: trả 201 Created kèm job vừa tạo
        Err(e) => ( // Lỗi DB: trả 500 kèm thông tin lỗi
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": format!("Loi DB: {}", e) })),
        )
            .into_response(),
    }
}

async fn list_jobs(State(pool): State<SqlitePool>) -> impl IntoResponse { // Handler GET /jobs - xem 50 job gần nhất
    let res = sqlx::query_as::<_, Job>( // Đọc danh sách job và ánh xạ sang Vec<Job>
        "SELECT id, job_type, payload, status, attempts, max_attempts, created_at FROM jobs ORDER BY id DESC LIMIT 50", // Sắp xếp job mới nhất lên đầu
    )
    .fetch_all(&pool) // Gom toàn bộ các dòng khớp thành Vec<Job>
    .await; // Chờ SQLite trả kết quả

    match res { // Kiểm tra kết quả truy vấn
        Ok(jobs) => (StatusCode::OK, Json(jobs)).into_response(), // Thành công: trả 200 OK kèm mảng JSON
        Err(e) => ( // Thất bại: trả 500 kèm chi tiết lỗi DB
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": format!("Loi DB: {}", e) })),
        )
            .into_response(),
    }
}

#[tokio::main] // Khởi tạo runtime bất đồng bộ Tokio
async fn main() { // Điểm vào chính của server hàng đợi
    let pool = SqlitePoolOptions::new() // Tạo bộ cấu hình pool kết nối SQLite
        .max_connections(5) // Mở tối đa 5 kết nối song song tới file DB
        .connect("sqlite:jobs.db?mode=rwc") // Mở file jobs.db; tự tạo file nếu chưa tồn tại
        .await // Chờ khởi tạo pool hoàn tất
        .expect("Khong ket noi duoc SQLite"); // Dừng tiến trình nếu không mở được file DB

    sqlx::query( // Tạo schema bảng jobs khi server khởi động
        r#"
        CREATE TABLE IF NOT EXISTS jobs (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            job_type TEXT NOT NULL,
            payload TEXT NOT NULL,
            status TEXT NOT NULL DEFAULT 'pending',
            attempts INTEGER NOT NULL DEFAULT 0,
            max_attempts INTEGER NOT NULL DEFAULT 3,
            created_at INTEGER NOT NULL
        )
        "#, // Định nghĩa 7 cột cơ bản của hàng đợi tác vụ
    )
    .execute(&pool) // Thực thi câu lệnh DDL trên SQLite
    .await // Chờ tạo bảng xong
    .expect("Khong tao duoc bang jobs"); // Dừng nếu không tạo được bảng

    let app = Router::new() // Khởi tạo bộ định tuyến Axum
        .route("/jobs", get(list_jobs).post(enqueue_job)) // Gắn GET và POST trên đường dẫn /jobs
        .with_state(pool); // Chia sẻ pool kết nối cho các handler

    let listener = TcpListener::bind("127.0.0.1:3000").await.unwrap(); // Mở cổng TCP 3000 trên localhost
    println!("Job Queue Server dang chay tai http://127.0.0.1:3000"); // In địa chỉ lắng nghe ra terminal
    axum::serve(listener, app).await.unwrap(); // Bắt đầu phục vụ request HTTP
}

// Terminal 1:

// PowerShell


// cargo run
// Terminal 2:

// PowerShell


// # 1. Đẩy 2 job mới vào hàng đợi
// Invoke-RestMethod -Uri "http://127.0.0.1:3000/jobs" -Method Post -ContentType "application/json" -Body '{"job_type": "run_backup", "payload": {"host": "linux-01", "path": "/etc"}}'
// Invoke-RestMethod -Uri "http://127.0.0.1:3000/jobs" -Method Post -ContentType "application/json" -Body '{"job_type": "build_image", "payload": {"tag": "v1"}, "max_attempts": 5}'

// # 2. Xem danh sách job đã lưu bền vững trong jobs.db
// Invoke-RestMethod -Uri "http://127.0.0.1:3000/jobs" -Method Get
// Thử tắt server (Ctrl + C), chạy lại cargo run rồi gọi lại GET /jobs: cả 2 job vẫn còn nguyên với status = "pending"
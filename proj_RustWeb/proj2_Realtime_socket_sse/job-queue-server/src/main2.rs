// Sang Bước 2: Cấp phát job nguyên tử (POST /jobs/claim) kèm lease_until.

// // Không cần thêm crate mới vào Cargo.toml. Thay vì chạy SELECT rồi mới chạy UPDATE ở hai lệnh tách rời (dễ khiến 2 Worker cùng đọc trúng 1 dòng pending), handler claim_job mở transaction SQLite và gộp việc chọn dòng cũ nhất + chuyển sang running vào một câu UPDATE ... RETURNING duy nhất.

use axum::{
    extract::State,
    http::StatusCode,
    response::IntoResponse,
    routing::{get, post}, // [M] Thêm post cho route POST /jobs/claim
    Json,
    Router,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::{sqlite::SqlitePoolOptions, FromRow, SqlitePool};
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::net::TcpListener;

#[derive(Debug, Serialize, FromRow)]
struct Job {
    id: i64,
    job_type: String,
    payload: String,
    status: String,
    attempts: i64,
    max_attempts: i64,
    worker_id: Option<String>, // [M] Tên Worker đang giữ job (None khi chưa có ai nhận)
    lease_until: Option<i64>,  // [M] Mốc Unix timestamp hết hạn giữ việc (None khi chưa claim)
    created_at: i64,
}

#[derive(Debug, Deserialize)]
struct EnqueueReq {
    job_type: String,
    payload: Value,
    max_attempts: Option<i64>,
}

#[derive(Debug, Deserialize)] // [M] Đọc JSON body khi Worker yêu cầu nhận việc
struct ClaimReq {
    // [M] Cấu trúc dữ liệu đầu vào cho POST /jobs/claim
    worker_id: String,       // [M] Định danh của Worker kéo job
    lease_secs: Option<i64>, // [M] Thời hạn giữ việc tính theo giây (mặc định 30s nếu bỏ trống)
}

fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

async fn enqueue_job(
    State(pool): State<SqlitePool>,
    Json(req): Json<EnqueueReq>,
) -> impl IntoResponse {
    let job_type = req.job_type.trim();
    if job_type.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "job_type khong duoc de trong" })),
        )
            .into_response();
    }

    let max_attempts = req.max_attempts.unwrap_or(3).clamp(1, 10);
    let payload_text = req.payload.to_string();
    let created_at = now_unix();

    let res = sqlx::query_as::<_, Job>(
        "INSERT INTO jobs (job_type, payload, status, attempts, max_attempts, created_at) VALUES (?, ?, 'pending', 0, ?, ?) RETURNING id, job_type, payload, status, attempts, max_attempts, worker_id, lease_until, created_at", // [M] Trả thêm worker_id và lease_until để khớp struct Job
    )
    .bind(job_type)
    .bind(&payload_text)
    .bind(max_attempts)
    .bind(created_at)
    .fetch_one(&pool)
    .await;

    match res {
        Ok(job) => (StatusCode::CREATED, Json(job)).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": format!("Loi DB: {}", e) })),
        )
            .into_response(),
    }
}

async fn list_jobs(State(pool): State<SqlitePool>) -> impl IntoResponse {
    let res = sqlx::query_as::<_, Job>(
        "SELECT id, job_type, payload, status, attempts, max_attempts, worker_id, lease_until, created_at FROM jobs ORDER BY id DESC LIMIT 50", // [M] Lấy thêm worker_id và lease_until
    )
    .fetch_all(&pool)
    .await;

    match res {
        Ok(jobs) => (StatusCode::OK, Json(jobs)).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": format!("Loi DB: {}", e) })),
        )
            .into_response(),
    }
}

async fn claim_job( // [M] Handler POST /jobs/claim - cấp phát 1 job pending cũ nhất theo FIFO
    State(pool): State<SqlitePool>, // [M] Lấy pool kết nối SQLite
    Json(req): Json<ClaimReq>, // [M] Parse worker_id và lease_secs từ body JSON
) -> impl IntoResponse { // [M] Trả 200 kèm Job, 204 nếu hết việc, hoặc 400/500 khi lỗi
    let worker_id = req.worker_id.trim(); // [M] Cắt khoảng trắng thừa ở hai đầu worker_id
    if worker_id.is_empty() { // [M] Không cho phép nhận việc khi thiếu tên Worker
        return ( // [M] Trả lỗi 400 Bad Request dạng JSON
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "worker_id khong duoc de trong" })),
        )
            .into_response();
    }

    let lease_secs = req.lease_secs.unwrap_or(30).clamp(5, 3600); // [M] Mặc định giữ việc 30s, giới hạn 5s..=3600s
    let lease_until = now_unix() + lease_secs; // [M] Tính mốc hết hạn giữ việc kể từ hiện tại

    let mut tx = match pool.begin().await { // [M] Mở transaction SQLite để thao tác nhận việc diễn ra nguyên tử
        Ok(tx) => tx, // [M] Mở transaction thành công
        Err(e) => { // [M] Báo lỗi 500 nếu không mở được transaction
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": format!("Loi DB: {}", e) })),
            )
                .into_response();
        }
    };

    let res = sqlx::query_as::<_, Job>( // [M] Chọn và khóa 1 job pending cũ nhất trong cùng 1 câu UPDATE
        r#"
        UPDATE jobs
        SET status = 'running',
            worker_id = ?1,
            lease_until = ?2,
            attempts = attempts + 1
        WHERE id = (
            SELECT id FROM jobs
            WHERE status = 'pending'
            ORDER BY id ASC
            LIMIT 1
        )
        RETURNING id, job_type, payload, status, attempts, max_attempts, worker_id, lease_until, created_at
        "#, // [M] Đổi trạng thái sang running, tăng attempts và trả về bản ghi vừa nhận
    )
    .bind(worker_id) // [M] Gán tham số ?1 (worker_id)
    .bind(lease_until) // [M] Gán tham số ?2 (lease_until)
    .fetch_optional(&mut *tx) // [M] Trả None nếu hiện không còn job pending nào
    .await; // [M] Chờ SQLite thực thi trong transaction

    match res { // [M] Xử lý kết quả câu UPDATE
        Ok(job_opt) => { // [M] Truy vấn thành công (có thể có job hoặc None)
            if let Err(e) = tx.commit().await { // [M] Chốt transaction để ghi thay đổi xuống file jobs.db
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({ "error": format!("Loi commit DB: {}", e) })),
                )
                    .into_response();
            }
            match job_opt { // [M] Trả HTTP status tùy theo hàng đợi còn việc hay không
                Some(job) => (StatusCode::OK, Json(job)).into_response(), // [M] Trả 200 OK kèm job vừa cấp phát
                None => StatusCode::NO_CONTENT.into_response(), // [M] Trả 204 No Content khi hàng đợi rỗng
            }
        }
        Err(e) => ( // [M] Khi lỗi, tx tự drop và rollback thay đổi chưa commit
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": format!("Loi DB: {}", e) })),
        )
            .into_response(),
    }
}

#[tokio::main]
async fn main() {
    let pool = SqlitePoolOptions::new()
        .max_connections(5)
        .connect("sqlite:jobs.db?mode=rwc")
        .await
        .expect("Khong ket noi duoc SQLite");

    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS jobs (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            job_type TEXT NOT NULL,
            payload TEXT NOT NULL,
            status TEXT NOT NULL DEFAULT 'pending',
            attempts INTEGER NOT NULL DEFAULT 0,
            max_attempts INTEGER NOT NULL DEFAULT 3,
            worker_id TEXT,
            lease_until INTEGER,
            created_at INTEGER NOT NULL
        )
        "#, // [M] Bổ sung 2 cột worker_id và lease_until cho bảng tạo mới
    )
    .execute(&pool)
    .await
    .expect("Khong tao duoc bang jobs");

    sqlx::query("ALTER TABLE jobs ADD COLUMN worker_id TEXT") // [M] Thêm cột worker_id nếu dùng lại file jobs.db từ Bước 1
        .execute(&pool) // [M] Thực thi migration nhẹ
        .await // [M] Chờ kết quả
        .ok(); // [M] Bỏ qua nếu cột worker_id đã có sẵn

    sqlx::query("ALTER TABLE jobs ADD COLUMN lease_until INTEGER") // [M] Thêm cột lease_until nếu dùng lại file jobs.db từ Bước 1
        .execute(&pool) // [M] Thực thi migration nhẹ
        .await // [M] Chờ kết quả
        .ok(); // [M] Bỏ qua nếu cột lease_until đã có sẵn

    let app = Router::new()
        .route("/jobs", get(list_jobs).post(enqueue_job))
        .route("/jobs/claim", post(claim_job)) // [M] Đăng ký endpoint POST /jobs/claim cho Worker kéo việc
        .with_state(pool);

    let listener = TcpListener::bind("127.0.0.1:3000").await.unwrap();
    println!("Job Queue Server dang chay tai http://127.0.0.1:3000");
    axum::serve(listener, app).await.unwrap();
}

// 2. Chạy và kiểm tra 2 Worker kéo việc không trùng nhau
// Terminal 1:

// PowerShell


// cd D:\A_Self_Proj\learn_os\proj_RustWeb\proj2_Realtime_socket_sse\job-queue-server
// cargo run
// Terminal 2:

// PowerShell


// # 1. Worker 1 nhận job đầu tiên (id = 1) với lease 20 giây
// Invoke-RestMethod -Uri "http://127.0.0.1:3000/jobs/claim" -Method Post -ContentType "application/json" -Body '{"worker_id": "rust-worker-01", "lease_secs": 20}'

// # 2. Worker 2 nhận job kế tiếp (id = 2, không trùng với job của Worker 1)
// Invoke-RestMethod -Uri "http://127.0.0.1:3000/jobs/claim" -Method Post -ContentType "application/json" -Body '{"worker_id": "rust-worker-02", "lease_secs": 20}'

// # 3. Khi không còn job pending nào, server trả HTTP 204 No Content
// curl.exe -i -X POST http://127.0.0.1:3000/jobs/claim -H "Content-Type: application/json" -d "{\"worker_id\": \"rust-worker-03\"}"
// Kiểm tra kết quả thấy job 1 và job 2 đều chuyển sang status = "running", attempts = 1 và có lease_until khác nhau.
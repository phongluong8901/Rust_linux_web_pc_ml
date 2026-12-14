// --- 1. IMPORT CÁC THƯ VIỆN CẦN THIẾT ---
use axum::{
    extract::State,   // Lấy đối tượng dùng chung (ở đây là SqlitePool) trong các handler
    http::StatusCode, // Các mã HTTP (201 Created, 500 Internal Server Error...)
    routing::{get, post}, // Định nghĩa route GET và POST
    Json,
    Router, // Json: parse/trả về JSON; Router: bộ định tuyến URL
};
use serde::{Deserialize, Serialize}; // Deserialize: JSON -> Struct; Serialize: Struct -> JSON
use sqlx::{
    sqlite::SqliteConnectOptions, // Cấu hình kết nối SQLite (ví dụ: tự tạo file nếu chưa có)
    FromRow,                      // Macro giúp tự động ánh xạ 1 dòng kết quả SQL thành Struct Rust
    SqlitePool, // Hồ kết nối (Connection Pool) tới SQLite, dùng an toàn cho nhiều task async cùng lúc
};
use std::str::FromStr; // Cung cấp hàm ::from_str() để parse chuỗi "sqlite://jobs.db"
use std::time::{Duration, SystemTime, UNIX_EPOCH}; // Dùng cho thời gian ngủ (sleep) và lấy timestamp hiện tại

// --- 2. CÁC STRUCT DỮ LIỆU ---

// Đại diện cho 1 dòng trong bảng `jobs` của SQLite
#[derive(Serialize, FromRow, Debug)] // Serialize: trả ra JSON; FromRow: đọc thẳng từ SQL; Debug: in log
struct Job {
    id: i64,                    // Khóa chính tự tăng (1, 2, 3...)
    job_type: String,           // Loại tác vụ (vd: "send_email", "resize_image")
    payload: String,            // Dữ liệu đầu vào của job (vd: email người nhận)
    status: String,             // Trạng thái: "pending" | "running" | "done" | "failed"
    attempts: i64,              // Số lần Worker đã thử chạy job này
    created_at: i64,            // Thời điểm tạo (Unix timestamp tính bằng giây)
    last_error: Option<String>, // Lưu thông báo lỗi lần gần nhất (None nếu chưa từng lỗi)
}

// Khuôn JSON người dùng gửi lên ở POST /jobs
#[derive(Deserialize)]
struct CreateJobReq {
    job_type: String,
    payload: String,
}

// Hàm tiện ích: lấy thời gian hiện tại dạng số giây tính từ 1970-01-01
fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

// --- 3. CÁC HTTP HANDLER (NHẬN & XEM JOB) ---

// POST /jobs — Đẩy 1 job mới vào hàng đợi với trạng thái ban đầu là 'pending'
async fn enqueue_job(
    State(pool): State<SqlitePool>,       // Lấy Connection Pool của SQLite
    Json(req): Json<CreateJobReq>,        // Parse JSON body từ client thành CreateJobReq
) -> Result<(StatusCode, Json<Job>), (StatusCode, String)> {
    let now = now_secs();

    // Chèn job mới vào bảng `jobs` và dùng `RETURNING` để lấy lại luôn bản ghi vừa tạo (kèm id tự tăng)
    let job = sqlx::query_as::<_, Job>(
        r#"
        INSERT INTO jobs (job_type, payload, status, attempts, created_at)
        VALUES (?, ?, 'pending', 0, ?)
        RETURNING id, job_type, payload, status, attempts, created_at, last_error
        "#,
    )
    .bind(&req.job_type)                  // Điền vào dấu `?` thứ 1 (chống SQL Injection)
    .bind(&req.payload)                   // Điền vào dấu `?` thứ 2
    .bind(now)                            // Điền vào dấu `?` thứ 3
    .fetch_one(&pool)                     // Thực thi và lấy đúng 1 dòng trả về
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    println!("[API] Da nhan Job #{} ({})", job.id, job.job_type);
    Ok((StatusCode::CREATED, Json(job)))  // Trả về HTTP 201 Created kèm JSON của job vừa tạo
}

// GET /jobs — Trả về danh sách 50 job mới nhất để theo dõi trạng thái
async fn list_jobs(
    State(pool): State<SqlitePool>,
) -> Result<Json<Vec<Job>>, (StatusCode, String)> {
    let jobs = sqlx::query_as::<_, Job>(
        "SELECT id, job_type, payload, status, attempts, created_at, last_error FROM jobs ORDER BY id DESC LIMIT 50",
    )
    .fetch_all(&pool)                     // Lấy toàn bộ các dòng khớp thành Vec<Job>
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    Ok(Json(jobs))
}

// --- 4. WORKER CHẠY NGẦM XỬ LÝ HÀNG ĐỢI ---

// Mỗi Worker là một vòng lặp vô tận chạy độc lập trên Tokio runtime
async fn run_worker(worker_id: usize, pool: SqlitePool) {
    println!("[Worker #{worker_id}] San sang nhan viec...");
    loop {
        // CỐT LÕI CỦA HÀNG ĐỢI: Giành lấy (claim) 1 job đang 'pending' bằng 1 câu UPDATE duy nhất (atomic).
        // Vì SQLite khóa ghi trong lúc UPDATE, nên dù có nhiều Worker chạy song song,
        // không bao giờ có chuyện 2 Worker cùng bốc trúng 1 job.
        let claimed = sqlx::query_as::<_, Job>(
            r#"
            UPDATE jobs
            SET status = 'running', attempts = attempts + 1
            WHERE id = (
                SELECT id FROM jobs WHERE status = 'pending' ORDER BY id ASC LIMIT 1
            )
            RETURNING id, job_type, payload, status, attempts, created_at, last_error
            "#,
        )
        .fetch_optional(&pool)            // Trả về Ok(Some(job)) nếu giành được việc, hoặc Ok(None) nếu hàng đợi đang trống
        .await;

        match claimed {
            Ok(Some(job)) => {
                println!(
                    "[Worker #{worker_id}] Dang xu ly Job #{} ({}) | payload='{}'",
                    job.id, job.job_type, job.payload
                );

                // Giả lập tác vụ nặng (gửi email, nén ảnh, gọi AI...) tốn 2 giây
                tokio::time::sleep(Duration::from_secs(2)).await;

                // Xử lý xong -> cập nhật trạng thái thành 'done'
                let _ = sqlx::query("UPDATE jobs SET status = 'done' WHERE id = ?")
                    .bind(job.id)
                    .execute(&pool)
                    .await;

                println!("[Worker #{worker_id}] Hoan thanh Job #{}!", job.id);
            }
            Ok(None) => {
                // Hàng đợi đang trống -> ngủ 500ms để đỡ tốn CPU rồi quét lại
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
            Err(e) => {
                // Nếu gặp lỗi DB (vd: file đang bận) -> in log, ngủ 1 giây rồi thử lại
                println!("[Worker #{worker_id}] Loi DB: {e}");
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        }
    }
}

// --- 5. HÀM MAIN KHỞI TẠO DB, WORKER & HTTP SERVER ---
#[tokio::main]
async fn main() {
    // 1. Cấu hình kết nối tới file SQLite `jobs.db` (tự tạo file mới nếu chưa tồn tại)
    let opts = SqliteConnectOptions::from_str("sqlite://jobs.db")
        .unwrap()
        .create_if_missing(true);
    let pool = SqlitePool::connect_with(opts).await.unwrap();

    // 2. Tạo bảng `jobs` nếu chạy lần đầu
    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS jobs (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            job_type TEXT NOT NULL,
            payload TEXT NOT NULL,
            status TEXT NOT NULL,
            attempts INTEGER NOT NULL DEFAULT 0,
            created_at INTEGER NOT NULL,
            last_error TEXT
        )
        "#,
    )
    .execute(&pool)
    .await
    .unwrap();

    // 3. Khởi chạy 2 Worker chạy song song ở nền.
    // `pool.clone()` rất nhẹ vì SqlitePool bên trong đã bọc sẵn Arc.
    for id in 1..=2 {
        tokio::spawn(run_worker(id, pool.clone()));
    }

    // 4. Khởi chạy HTTP server Axum ở cổng 18083
    let app = Router::new()
        .route("/jobs", post(enqueue_job).get(list_jobs)) // POST /jobs để thêm, GET /jobs để xem danh sách
        .with_state(pool);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:18083")
        .await
        .unwrap();
    println!("[job-queue-web] Dang chay tai http://127.0.0.1:18083");
    axum::serve(listener, app).await.unwrap();
}

// 4. Chạy và kiểm tra
// Cửa sổ 1:

// PowerShell


// cargo run
// Cửa sổ 2 — Đẩy nhanh 4 job vào hàng đợi cùng lúc:

// PowerShell


// 1..4 | ForEach-Object {
//   Invoke-RestMethod -Method Post -Uri "http://127.0.0.1:18083/jobs" -ContentType "application/json" -Body "{`"job_type`":`"send_email`",`"payload`":`"user_$_@test.com`"}"
// }
// Quan sát cửa sổ 1: Worker #1 và Worker #2 sẽ tự chia nhau chạy song song từng cặp job (mỗi job 2 giây) mà không bao giờ tranh chấp hay chạy trùng nhau.

// Xem lại danh sách và trạng thái job:

// PowerShell


// curl.exe "http://127.0.0.1:18083/jobs"
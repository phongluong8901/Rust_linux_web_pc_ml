// Sang Bước 4 (bước cuối của job-queue-server): Tác vụ nền thu hồi job treo quá hạn lease_until.

// Không cần thêm thư viện mới vào Cargo.toml vì tokio đã bật features = ["full"] (có sẵn tokio::spawn và tokio::time). Khi một Worker nhận việc rồi tắt đột ngột mà không gọi ack hay fail, vòng lặp nền chạy mỗi 2 giây sẽ quét các dòng running có lease_until đã qua mốc hiện tại: nếu attempts còn nhỏ hơn max_attempts thì trả về pending để Worker khác nhận lại, còn nếu đã chạm max_attempts thì chuyển thẳng sang dead để tránh lặp vô hạn.

use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::IntoResponse,
    routing::{get, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::{sqlite::SqlitePoolOptions, FromRow, SqlitePool};
use std::time::{Duration, SystemTime, UNIX_EPOCH}; // [M] Thêm Duration cho chu kỳ quét lease quá hạn
use tokio::{
    net::TcpListener,
    time::{self, MissedTickBehavior}, // [M] Thêm bộ hẹn giờ định kỳ cho tác vụ nền
};

#[derive(Debug, Serialize, FromRow)]
struct Job {
    id: i64,
    job_type: String,
    payload: String,
    status: String,
    attempts: i64,
    max_attempts: i64,
    worker_id: Option<String>,
    lease_until: Option<i64>,
    run_after: i64,
    last_error: Option<String>,
    created_at: i64,
}

#[derive(Debug, Deserialize)]
struct EnqueueReq {
    job_type: String,
    payload: Value,
    max_attempts: Option<i64>,
}

#[derive(Debug, Deserialize)]
struct ClaimReq {
    worker_id: String,
    lease_secs: Option<i64>,
}

#[derive(Debug, Deserialize)]
struct AckReq {
    worker_id: String,
}

#[derive(Debug, Deserialize)]
struct FailReq {
    worker_id: String,
    error: String,
}

fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

async fn reclaim_expired_leases(pool: &SqlitePool) -> Result<u64, sqlx::Error> { // [M] Quét và thu hồi job hết hạn giữ việc
    let now = now_unix(); // [M] Lấy mốc thời gian hiện tại để so sánh với lease_until
    let res = sqlx::query( // [M] Cập nhật nguyên tử toàn bộ job quá hạn trong 1 câu SQL
        r#"
        UPDATE jobs
        SET status = CASE WHEN attempts >= max_attempts THEN 'dead' ELSE 'pending' END,
            worker_id = NULL,
            lease_until = NULL,
            run_after = ?1,
            last_error = 'lease expired (worker timeout)'
        WHERE status = 'running' AND lease_until IS NOT NULL AND lease_until <= ?1
        "#, // [M] Chạm max_attempts thì sang dead; còn lượt thì trả về pending ngay lập tức
    )
    .bind(now) // [M] Gán tham số ?1 (thời điểm hiện tại)
    .execute(pool) // [M] Thực thi trên pool SQLite
    .await?; // [M] Đẩy lỗi SQL lên hàm gọi nếu truy vấn thất bại

    Ok(res.rows_affected()) // [M] Trả số dòng job vừa được thu hồi
}

fn spawn_lease_reaper(pool: SqlitePool) { // [M] Khởi chạy tác vụ nền chạy song song với HTTP server
    tokio::spawn(async move { // [M] Tách task bất đồng bộ độc lập trên runtime Tokio
        let mut ticker = time::interval(Duration::from_secs(2)); // [M] Quét định kỳ mỗi 2 giây
        ticker.set_missed_tick_behavior(MissedTickBehavior::Skip); // [M] Bỏ qua nhịp lỡ nếu DB đang bận

        loop { // [M] Duy trì vòng quét trong suốt thời gian server hoạt động
            ticker.tick().await; // [M] Chờ tới nhịp quét kế tiếp
            match reclaim_expired_leases(&pool).await { // [M] Gọi hàm thu hồi job quá hạn
                Ok(count) if count > 0 => { // [M] Chỉ ghi log khi có ít nhất 1 job được thu hồi
                    println!("[Reaper] Da thu hoi {} job qua han lease.", count); // [M] In số lượng job vừa xử lý
                }
                Ok(_) => {} // [M] Không có job treo thì bỏ qua để terminal gọn
                Err(e) => { // [M] Giữ task nền tiếp tục chạy nếu SQLite tạm thời bận
                    eprintln!("[Reaper] Loi quet lease: {}", e); // [M] Ghi lỗi ra stderr
                }
            }
        }
    });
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
        "INSERT INTO jobs (job_type, payload, status, attempts, max_attempts, run_after, created_at) VALUES (?, ?, 'pending', 0, ?, ?, ?) RETURNING id, job_type, payload, status, attempts, max_attempts, worker_id, lease_until, run_after, last_error, created_at",
    )
    .bind(job_type)
    .bind(&payload_text)
    .bind(max_attempts)
    .bind(created_at)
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
        "SELECT id, job_type, payload, status, attempts, max_attempts, worker_id, lease_until, run_after, last_error, created_at FROM jobs ORDER BY id DESC LIMIT 50",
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

async fn claim_job(
    State(pool): State<SqlitePool>,
    Json(req): Json<ClaimReq>,
) -> impl IntoResponse {
    let worker_id = req.worker_id.trim();
    if worker_id.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "worker_id khong duoc de trong" })),
        )
            .into_response();
    }

    let now = now_unix();
    let lease_secs = req.lease_secs.unwrap_or(30).clamp(5, 3600);
    let lease_until = now + lease_secs;

    let mut tx = match pool.begin().await {
        Ok(tx) => tx,
        Err(e) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": format!("Loi DB: {}", e) })),
            )
                .into_response();
        }
    };

    let res = sqlx::query_as::<_, Job>(
        r#"
        UPDATE jobs
        SET status = 'running',
            worker_id = ?1,
            lease_until = ?2,
            attempts = attempts + 1
        WHERE id = (
            SELECT id FROM jobs
            WHERE status = 'pending' AND run_after <= ?3
            ORDER BY id ASC
            LIMIT 1
        )
        RETURNING id, job_type, payload, status, attempts, max_attempts, worker_id, lease_until, run_after, last_error, created_at
        "#,
    )
    .bind(worker_id)
    .bind(lease_until)
    .bind(now)
    .fetch_optional(&mut *tx)
    .await;

    match res {
        Ok(job_opt) => {
            if let Err(e) = tx.commit().await {
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({ "error": format!("Loi commit DB: {}", e) })),
                )
                    .into_response();
            }
            match job_opt {
                Some(job) => (StatusCode::OK, Json(job)).into_response(),
                None => StatusCode::NO_CONTENT.into_response(),
            }
        }
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": format!("Loi DB: {}", e) })),
        )
            .into_response(),
    }
}

async fn ack_job(
    Path(id): Path<i64>,
    State(pool): State<SqlitePool>,
    Json(req): Json<AckReq>,
) -> impl IntoResponse {
    let worker_id = req.worker_id.trim();
    if worker_id.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "worker_id khong duoc de trong" })),
        )
            .into_response();
    }

    let res = sqlx::query_as::<_, Job>(
        r#"
        UPDATE jobs
        SET status = 'completed',
            lease_until = NULL,
            last_error = NULL
        WHERE id = ?1 AND status = 'running' AND worker_id = ?2
        RETURNING id, job_type, payload, status, attempts, max_attempts, worker_id, lease_until, run_after, last_error, created_at
        "#,
    )
    .bind(id)
    .bind(worker_id)
    .fetch_optional(&pool)
    .await;

    match res {
        Ok(Some(job)) => (StatusCode::OK, Json(job)).into_response(),
        Ok(None) => (
            StatusCode::CONFLICT,
            Json(json!({ "error": "Job khong o trang thai running hoac sai worker_id" })),
        )
            .into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": format!("Loi DB: {}", e) })),
        )
            .into_response(),
    }
}

async fn fail_job(
    Path(id): Path<i64>,
    State(pool): State<SqlitePool>,
    Json(req): Json<FailReq>,
) -> impl IntoResponse {
    let worker_id = req.worker_id.trim();
    if worker_id.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "worker_id khong duoc de trong" })),
        )
            .into_response();
    }

    let err_msg = {
        let trimmed = req.error.trim();
        if trimmed.is_empty() { "unknown error" } else { trimmed }
    };

    let mut tx = match pool.begin().await {
        Ok(tx) => tx,
        Err(e) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": format!("Loi DB: {}", e) })),
            )
                .into_response();
        }
    };

    let meta = sqlx::query_as::<_, (i64, i64)>(
        "SELECT attempts, max_attempts FROM jobs WHERE id = ?1 AND status = 'running' AND worker_id = ?2",
    )
    .bind(id)
    .bind(worker_id)
    .fetch_optional(&mut *tx)
    .await;

    let (attempts, max_attempts) = match meta {
        Ok(Some(pair)) => pair,
        Ok(None) => {
            return (
                StatusCode::CONFLICT,
                Json(json!({ "error": "Job khong o trang thai running hoac sai worker_id" })),
            )
                .into_response();
        }
        Err(e) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": format!("Loi DB: {}", e) })),
            )
                .into_response();
        }
    };

    let now = now_unix();
    let (next_status, run_after) = if attempts >= max_attempts {
        ("dead", now)
    } else {
        let shift = (attempts - 1).clamp(0, 6) as u32;
        let delay_secs = 2_i64 << shift;
        ("pending", now + delay_secs)
    };

    let updated = sqlx::query_as::<_, Job>(
        r#"
        UPDATE jobs
        SET status = ?1,
            worker_id = NULL,
            lease_until = NULL,
            run_after = ?2,
            last_error = ?3
        WHERE id = ?4 AND status = 'running' AND worker_id = ?5
        RETURNING id, job_type, payload, status, attempts, max_attempts, worker_id, lease_until, run_after, last_error, created_at
        "#,
    )
    .bind(next_status)
    .bind(run_after)
    .bind(err_msg)
    .bind(id)
    .bind(worker_id)
    .fetch_one(&mut *tx)
    .await;

    match updated {
        Ok(job) => {
            if let Err(e) = tx.commit().await {
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({ "error": format!("Loi commit DB: {}", e) })),
                )
                    .into_response();
            }
            (StatusCode::OK, Json(job)).into_response()
        }
        Err(e) => (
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
            run_after INTEGER NOT NULL DEFAULT 0,
            last_error TEXT,
            created_at INTEGER NOT NULL
        )
        "#,
    )
    .execute(&pool)
    .await
    .expect("Khong tao duoc bang jobs");

    sqlx::query("ALTER TABLE jobs ADD COLUMN worker_id TEXT")
        .execute(&pool)
        .await
        .ok();

    sqlx::query("ALTER TABLE jobs ADD COLUMN lease_until INTEGER")
        .execute(&pool)
        .await
        .ok();

    sqlx::query("ALTER TABLE jobs ADD COLUMN run_after INTEGER NOT NULL DEFAULT 0")
        .execute(&pool)
        .await
        .ok();

    sqlx::query("ALTER TABLE jobs ADD COLUMN last_error TEXT")
        .execute(&pool)
        .await
        .ok();

    spawn_lease_reaper(pool.clone()); // [M] Clone handle pool (dùng Arc bên trong) giao cho tác vụ nền

    let app = Router::new()
        .route("/jobs", get(list_jobs).post(enqueue_job))
        .route("/jobs/claim", post(claim_job))
        .route("/jobs/{id}/ack", post(ack_job))
        .route("/jobs/{id}/fail", post(fail_job))
        .with_state(pool);

    let listener = TcpListener::bind("127.0.0.1:3000").await.unwrap();
    println!("Job Queue Server dang chay tai http://127.0.0.1:3000");
    axum::serve(listener, app).await.unwrap();
}

// 2. Chạy và giả lập Worker sập giữa chừng
// Terminal 1:

// PowerShell


// cd D:\A_Self_Proj\learn_os\proj_RustWeb\proj2_Realtime_socket_sse\job-queue-server
// cargo run
// Terminal 2:

// PowerShell


// # 1. Tạo job có max_attempts = 2
// $j = Invoke-RestMethod -Uri "http://127.0.0.1:3000/jobs" -Method Post -ContentType "application/json" -Body '{"job_type": "render_frame", "payload": {"frame": 42}, "max_attempts": 2}'

// # 2. Worker 1 nhận job với lease tối thiểu 5 giây rồi im lặng (giả lập sập tiến trình)
// Invoke-RestMethod -Uri "http://127.0.0.1:3000/jobs/claim" -Method Post -ContentType "application/json" -Body '{"worker_id": "rust-worker-01", "lease_secs": 5}'

// # 3. Chờ 8 giây để hết hạn lease và tác vụ nền kịp quét -> job quay về pending
// Start-Sleep -Seconds 8
// Invoke-RestMethod -Uri "http://127.0.0.1:3000/jobs" -Method Get | Where-Object { $_.id -eq $j.id }

// # 4. Worker 2 kéo lại job đó (attempts = 2) rồi tiếp tục im lặng -> hết lượt sẽ sang dead
// Invoke-RestMethod -Uri "http://127.0.0.1:3000/jobs/claim" -Method Post -ContentType "application/json" -Body '{"worker_id": "rust-worker-02", "lease_secs": 5}'
// Start-Sleep -Seconds 8
// Invoke-RestMethod -Uri "http://127.0.0.1:3000/jobs" -Method Get | Where-Object { $_.id -eq $j.id }
// Bên Terminal 1 sẽ xuất hiện hai dòng [Reaper] Da thu hoi 1 job qua han lease.: lần đầu job trở về pending kèm last_error = "lease expired (worker timeout)" để rust-worker-02 nhận lại, lần hai do attempts đã đạt 2 bằng max_attempts nên chuyển thẳng sang dead. Xong bước này là khép lại job-queue-server; báo mình khi bạn sẵn sàng chuyển sang project tiếp theo là job-worker-runner (tiến trình Worker tự vòng lặp kéo job, chạy lệnh và gọi ack/fail tự độ

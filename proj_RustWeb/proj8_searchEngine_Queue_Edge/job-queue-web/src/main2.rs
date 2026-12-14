// Sang Bước 2: Retry tự động với Exponential Backoff ($2^n$ giây) & Dead Letter Queue (DLQ).

// Cơ chế mới:

// Thêm 2 cột vào bảng jobs: run_at (thời điểm sớm nhất Worker được phép bốc job) và max_attempts (số lần thử tối đa, mặc định 3).

// Khi Worker chạy lỗi:

// Nếu attempts < max_attempts → trả job về pending và lùi lịch chạy lại sau 2^attempts giây (lỗi lần 1 đợi 2s, lần 2 đợi 4s).

// Nếu đã hết lượt (attempts >= max_attempts) → đẩy thẳng sang dlq (Dead Letter Queue) để kỹ sư kiểm tra, tránh kẹt hàng đợi.

// Thêm 2 API mới: GET /dlq (xem các job chết) và POST /jobs/{id}/retry (hồi sinh job từ DLQ).
// Giả lập lỗi để dễ test: payload chứa fail sẽ luôn lỗi (rơi vào DLQ), còn chứa flaky sẽ lỗi ở lần 1 nhưng tự thành công ở lần 2.

use axum::{
    extract::{Path, State}, // [M] Thêm Path để lấy {id} trong /jobs/{id}/retry
    http::StatusCode,
    routing::{get, post},
    Json,
    Router,
};
use serde::{Deserialize, Serialize};
use sqlx::{sqlite::SqliteConnectOptions, FromRow, SqlitePool};
use std::str::FromStr;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(Serialize, FromRow, Debug)]
struct Job {
    id: i64,
    job_type: String,
    payload: String,
    status: String, // pending | running | done | dlq
    attempts: i64,
    max_attempts: i64, // [M] Số lần thử tối đa trước khi đẩy vào DLQ
    run_at: i64,       // [M] Thời điểm (Unix timestamp) Worker được phép chạy job này
    created_at: i64,
    last_error: Option<String>,
}

#[derive(Deserialize)]
struct CreateJobReq {
    job_type: String,
    payload: String,
    max_attempts: Option<i64>, // [M] Cho phép tùy chỉnh số lần retry (mặc định là 3)
}


fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

// POST /jobs — Đẩy job mới vào hàng đợi (chạy ngay vì run_at = now)
async fn enqueue_job(
    State(pool): State<SqlitePool>,
    Json(req): Json<CreateJobReq>,
) -> Result<(StatusCode, Json<Job>), (StatusCode, String)> {
    let now = now_secs();
    let max_attempts = req.max_attempts.unwrap_or(3);

    let job = sqlx::query_as::<_, Job>(
        r#"
        INSERT INTO jobs (job_type, payload, status, attempts, max_attempts, run_at, created_at)
        VALUES (?, ?, 'pending', 0, ?, ?, ?)
        RETURNING id, job_type, payload, status, attempts, max_attempts, run_at, created_at, last_error
        "#,
    )
    .bind(&req.job_type)
    .bind(&req.payload)
    .bind(max_attempts)
    .bind(now)
    .bind(now)
    .fetch_one(&pool)
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    println!("[API] Da nhan Job #{} ({})", job.id, job.job_type);
    Ok((StatusCode::CREATED, Json(job)))
}

// GET /jobs — Lấy 50 job mới nhất
async fn list_jobs(
    State(pool): State<SqlitePool>,
) -> Result<Json<Vec<Job>>, (StatusCode, String)> {
    let jobs = sqlx::query_as::<_, Job>(
        "SELECT id, job_type, payload, status, attempts, max_attempts, run_at, created_at, last_error FROM jobs ORDER BY id DESC LIMIT 50",
    )
    .fetch_all(&pool)
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    Ok(Json(jobs))
}

// [M] GET /dlq — Xem danh sách các job đã chết (rơi vào Dead Letter Queue)
async fn list_dlq(
    State(pool): State<SqlitePool>,
) -> Result<Json<Vec<Job>>, (StatusCode, String)> {
    let jobs = sqlx::query_as::<_, Job>(
        "SELECT id, job_type, payload, status, attempts, max_attempts, run_at, created_at, last_error FROM jobs WHERE status = 'dlq' ORDER BY id DESC",
    )
    .fetch_all(&pool)
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    Ok(Json(jobs))
}

// [M] POST /jobs/{id}/retry — Hồi sinh 1 job từ DLQ để chạy lại từ đầu
async fn retry_job(
    State(pool): State<SqlitePool>,
    Path(id): Path<i64>,
) -> Result<String, (StatusCode, String)> {
    let now = now_secs();
    let res = sqlx::query(
        "UPDATE jobs SET status = 'pending', attempts = 0, run_at = ?, last_error = NULL WHERE id = ?",
    )
    .bind(now)
    .bind(id)
    .execute(&pool)
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    if res.rows_affected() == 0 {
        return Err((StatusCode::NOT_FOUND, format!("Khong tim thay Job #{id}\n")));
    }

    println!("[API] Da dua Job #{id} tu DLQ quay lai hang doi!");
    Ok(format!("OK: Da dua Job #{id} quay lai trang thai pending.\n"))
}

// [M] Hàm giả lập thực thi job (có kịch bản lỗi để test Retry & DLQ)
async fn execute_job(job: &Job) -> Result<(), String> {
    tokio::time::sleep(Duration::from_secs(1)).await;

    // Nếu payload chứa "fail" -> luôn báo lỗi (để test rơi vào DLQ)
    if job.payload.contains("fail") {
        return Err("Loi ket noi dich vu ben ngoai (Timeout)".to_string());
    }

    // Nếu payload chứa "flaky" -> lỗi ở lần 1, thành công từ lần 2 trở đi (test Backoff)
    if job.payload.contains("flaky") && job.attempts == 1 {
        return Err("Loi mang tam thoi o lan thu 1".to_string());
    }

    Ok(())
}

// Worker chạy ngầm: chỉ bốc các job `pending` đã đến giờ chạy (`run_at <= now`)
async fn run_worker(worker_id: usize, pool: SqlitePool) {
    println!("[Worker #{worker_id}] San sang nhan viec...");
    loop {
        let now = now_secs();

        // [M] Thêm điều kiện `AND run_at <= ?` để tôn trọng lịch Exponential Backoff
        let claimed = sqlx::query_as::<_, Job>(
            r#"
            UPDATE jobs
            SET status = 'running', attempts = attempts + 1
            WHERE id = (
                SELECT id FROM jobs
                WHERE status = 'pending' AND run_at <= ?
                ORDER BY run_at ASC, id ASC
                LIMIT 1
            )
            RETURNING id, job_type, payload, status, attempts, max_attempts, run_at, created_at, last_error
            "#,
        )
        .bind(now)
        .fetch_optional(&pool)
        .await;

        match claimed {
            Ok(Some(job)) => {
                println!(
                    "[Worker #{worker_id}] Chay Job #{} (lan {}/{}) | payload='{}'",
                    job.id, job.attempts, job.max_attempts, job.payload
                );

                match execute_job(&job).await {
                    Ok(()) => {
                        let _ = sqlx::query(
                            "UPDATE jobs SET status = 'done', last_error = NULL WHERE id = ?",
                        )
                        .bind(job.id)
                        .execute(&pool)
                        .await;
                        println!("[Worker #{worker_id}] Hoan thanh Job #{}!", job.id);
                    }
                    Err(err_msg) => {
                        // [M] Xử lý lỗi: còn lượt -> lùi lịch 2^attempts giây; hết lượt -> đẩy vào DLQ
                        if job.attempts < job.max_attempts {
                            let delay = 2_i64.pow(job.attempts as u32); // 2s -> 4s -> 8s...
                            let next_run = now_secs() + delay;

                            let _ = sqlx::query(
                                "UPDATE jobs SET status = 'pending', run_at = ?, last_error = ? WHERE id = ?",
                            )
                            .bind(next_run)
                            .bind(&err_msg)
                            .bind(job.id)
                            .execute(&pool)
                            .await;

                            println!(
                                "[Worker #{worker_id}] Job #{} LOI ({err_msg}) -> Retry sau {delay}s!",
                                job.id
                            );
                        } else {
                            let _ = sqlx::query(
                                "UPDATE jobs SET status = 'dlq', last_error = ? WHERE id = ?",
                            )
                            .bind(&err_msg)
                            .bind(job.id)
                            .execute(&pool)
                            .await;

                            println!(
                                "[Worker #{worker_id}] Job #{} het luot ({}/{}) -> Day vao DLQ!",
                                job.id, job.attempts, job.max_attempts
                            );
                        }
                    }
                }
            }
            Ok(None) => {
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
            Err(e) => {
                println!("[Worker #{worker_id}] Loi DB: {e}");
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        }
    }
}

#[tokio::main]
async fn main() {
    let opts = SqliteConnectOptions::from_str("sqlite://jobs.db")
        .unwrap()
        .create_if_missing(true);
    let pool = SqlitePool::connect_with(opts).await.unwrap();

    // [M] Bảng mới có thêm cột `max_attempts` và `run_at`
    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS jobs (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            job_type TEXT NOT NULL,
            payload TEXT NOT NULL,
            status TEXT NOT NULL,
            attempts INTEGER NOT NULL DEFAULT 0,
            max_attempts INTEGER NOT NULL DEFAULT 3,
            run_at INTEGER NOT NULL,
            created_at INTEGER NOT NULL,
            last_error TEXT
        )
        "#,
    )
    .execute(&pool)
    .await
    .unwrap();

    for id in 1..=2 {
        tokio::spawn(run_worker(id, pool.clone()));
    }

    let app = Router::new()
        .route("/jobs", post(enqueue_job).get(list_jobs))
        .route("/dlq", get(list_dlq))                  // [M] Xem Dead Letter Queue
        .route("/jobs/{id}/retry", post(retry_job))    // [M] Hồi sinh job từ DLQ
        .with_state(pool);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:18083")
        .await
        .unwrap();
    println!("[job-queue-web] Buoc 2 (Retry Backoff + DLQ) dang chay tai http://127.0.0.1:18083");
    axum::serve(listener, app).await.unwrap();
}

// 2. Chạy và kiểm tra
// Lưu ý: Vì bảng jobs vừa thêm 2 cột mới (max_attempts, run_at), bạn hãy xóa file jobs.db cũ trước khi chạy lại:

// PowerShell


// Remove-Item jobs.db -ErrorAction SilentlyContinue
// cargo run
// Ở cửa sổ PowerShell 2, test đủ 2 kịch bản:

// Job flaky (lỗi lần 1, tự đợi 2 giây rồi chạy lại thành công ở lần 2):

// PowerShell


// Invoke-RestMethod -Method Post -Uri "http://127.0.0.1:18083/jobs" -ContentType "application/json" -Body '{"job_type":"send_email","payload":"flaky_user@test.com"}'
// Job fail (lỗi 3 lần với lịch 2s → 4s rồi rơi vào DLQ):

// PowerShell


// Invoke-RestMethod -Method Post -Uri "http://127.0.0.1:18083/jobs" -ContentType "application/json" -Body '{"job_type":"charge_card","payload":"fail_order_99"}'
// Sau khoảng 10 giây, kiểm tra DLQ và thử hồi sinh Job #2:

// PowerShell


// curl.exe "http://127.0.0.1:18083/dlq"
// curl.exe -X POST "http://127.0.0.1:18083/jobs/2/retry"

// Sang Bước 3: Hoàn thành (POST /jobs/{id}/ack) & Xử lý lỗi kèm Backoff (POST /jobs/{id}/fail).

// Không cần thêm crate mới vào Cargo.toml. Cả hai endpoint đều kiểm tra cặp điều kiện status = 'running' AND worker_id = ? để ngăn Worker cũ (đã quá hạn giữ việc) ghi đè kết quả lên Worker mới; riêng attempts đã được cộng 1 ngay lúc claim_job nên fail_job so sánh trực tiếp attempts >= max_attempts để chuyển sang dead, còn chưa chạm trần thì hẹn run_after tăng dần (2s -> 4s -> 8s...).

use axum::{
    extract::{Path, State}, // [M] Thêm Path để lấy tham số {id} trên URL
    http::StatusCode,
    response::IntoResponse,
    routing::{get, post},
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
    worker_id: Option<String>,
    lease_until: Option<i64>,
    run_after: i64, // [M] Mốc Unix timestamp sớm nhất job được phép claim lại
    last_error: Option<String>, // [M] Nội dung lỗi của lần thất bại gần nhất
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

#[derive(Debug, Deserialize)] // [M] Đọc JSON body khi Worker xác nhận hoàn thành job
struct AckReq {
    // [M] Dữ liệu đầu vào cho POST /jobs/{id}/ack
    worker_id: String, // [M] Tên Worker đang giữ job để đối chiếu quyền sở hữu
}

#[derive(Debug, Deserialize)] // [M] Đọc JSON body khi Worker báo chạy job thất bại
struct FailReq {
    // [M] Dữ liệu đầu vào cho POST /jobs/{id}/fail
    worker_id: String, // [M] Tên Worker đang giữ job
    error: String,     // [M] Lý do lỗi để lưu vào cột last_error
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
        "INSERT INTO jobs (job_type, payload, status, attempts, max_attempts, run_after, created_at) VALUES (?, ?, 'pending', 0, ?, ?, ?) RETURNING id, job_type, payload, status, attempts, max_attempts, worker_id, lease_until, run_after, last_error, created_at", // [M] Ghi run_after = created_at để claim được ngay và trả đủ cột
    )
    .bind(job_type)
    .bind(&payload_text)
    .bind(max_attempts)
    .bind(created_at) // [M] Gán run_after ban đầu bằng thời điểm tạo job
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
        "SELECT id, job_type, payload, status, attempts, max_attempts, worker_id, lease_until, run_after, last_error, created_at FROM jobs ORDER BY id DESC LIMIT 50", // [M] Lấy thêm run_after và last_error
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

    let now = now_unix(); // [M] Lấy 1 mốc thời gian thống nhất cho cả kiểm tra run_after và tính lease
    let lease_secs = req.lease_secs.unwrap_or(30).clamp(5, 3600);
    let lease_until = now + lease_secs; // [M] Cộng lease_secs từ cùng biến now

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
        "#, // [M] Chỉ nhận job pending đã đến hạn run_after và trả thêm 2 cột mới
    )
    .bind(worker_id)
    .bind(lease_until)
    .bind(now) // [M] Gán tham số ?3 (thời điểm hiện tại)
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

async fn ack_job( // [M] Handler POST /jobs/{id}/ack - đánh dấu job hoàn thành
    Path(id): Path<i64>, // [M] Trích xuất ID job từ đường dẫn URL
    State(pool): State<SqlitePool>, // [M] Lấy pool kết nối SQLite
    Json(req): Json<AckReq>, // [M] Đọc worker_id gửi kèm
) -> impl IntoResponse { // [M] Trả 200 kèm job completed, hoặc 400/409/500
    let worker_id = req.worker_id.trim(); // [M] Cắt khoảng trắng thừa ở worker_id
    if worker_id.is_empty() { // [M] Từ chối nếu thiếu tên Worker
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "worker_id khong duoc de trong" })),
        )
            .into_response();
    }

    let res = sqlx::query_as::<_, Job>( // [M] Chỉ chốt completed nếu đúng Worker đang giữ job
        r#"
        UPDATE jobs
        SET status = 'completed',
            lease_until = NULL,
            last_error = NULL
        WHERE id = ?1 AND status = 'running' AND worker_id = ?2
        RETURNING id, job_type, payload, status, attempts, max_attempts, worker_id, lease_until, run_after, last_error, created_at
        "#, // [M] Xóa hạn lease và lỗi cũ khi job chạy xong
    )
    .bind(id) // [M] Gán tham số ?1 (id)
    .bind(worker_id) // [M] Gán tham số ?2 (worker_id)
    .fetch_optional(&pool) // [M] Trả None nếu sai ID, sai trạng thái hoặc sai chủ sở hữu
    .await; // [M] Chờ SQLite cập nhật

    match res { // [M] Phân nhánh kết quả ACK
        Ok(Some(job)) => (StatusCode::OK, Json(job)).into_response(), // [M] Thành công: trả 200 OK kèm job
        Ok(None) => ( // [M] Không khớp điều kiện running + worker_id
            StatusCode::CONFLICT, // [M] Trả mã 409 Conflict báo xung đột trạng thái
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

async fn fail_job( // [M] Handler POST /jobs/{id}/fail - hẹn retry theo backoff hoặc chuyển sang dead
    Path(id): Path<i64>, // [M] Trích xuất ID job từ đường dẫn URL
    State(pool): State<SqlitePool>, // [M] Lấy pool kết nối SQLite
    Json(req): Json<FailReq>, // [M] Đọc worker_id và thông báo lỗi
) -> impl IntoResponse { // [M] Trả 200 kèm trạng thái mới (pending hoặc dead)
    let worker_id = req.worker_id.trim(); // [M] Cắt khoảng trắng thừa ở worker_id
    if worker_id.is_empty() { // [M] Từ chối nếu thiếu tên Worker
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "worker_id khong duoc de trong" })),
        )
            .into_response();
    }

    let err_msg = { // [M] Chuẩn hóa chuỗi lỗi, gán nhãn mặc định nếu client gửi rỗng
        let trimmed = req.error.trim();
        if trimmed.is_empty() { "unknown error" } else { trimmed }
    };

    let mut tx = match pool.begin().await { // [M] Mở transaction để đọc attempts và cập nhật nguyên tử
        Ok(tx) => tx,
        Err(e) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": format!("Loi DB: {}", e) })),
            )
                .into_response();
        }
    };

    let meta = sqlx::query_as::<_, (i64, i64)>( // [M] Đọc số lần đã thử (đã tăng lúc claim) và giới hạn tối đa
        "SELECT attempts, max_attempts FROM jobs WHERE id = ?1 AND status = 'running' AND worker_id = ?2",
    )
    .bind(id) // [M] Gán ?1 (id)
    .bind(worker_id) // [M] Gán ?2 (worker_id)
    .fetch_optional(&mut *tx) // [M] Trả None nếu job không thuộc Worker này
    .await;

    let (attempts, max_attempts) = match meta { // [M] Kiểm tra kết quả đọc metadata của job
        Ok(Some(pair)) => pair, // [M] Lấy cặp (attempts, max_attempts)
        Ok(None) => { // [M] Job không ở trạng thái running hoặc sai worker_id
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

    let now = now_unix(); // [M] Lấy mốc thời gian hiện tại để tính lịch chạy lại
    let (next_status, run_after) = if attempts >= max_attempts { // [M] Đã dùng hết số lần thử cho phép
        ("dead", now) // [M] Ngừng retry, đưa vào trạng thái dead để kiểm tra thủ công
    } else { // [M] Vẫn còn lượt thử -> tính độ trễ lũy thừa: 2s, 4s, 8s... tối đa 128s
        let shift = (attempts - 1).clamp(0, 6) as u32; // [M] Giới hạn số mũ trong 0..=6 tránh tràn số
        let delay_secs = 2_i64 << shift; // [M] Dịch bit tính nhanh 2 * 2^shift giây
        ("pending", now + delay_secs) // [M] Trả về pending nhưng trì hoãn tới mốc run_after
    };

    let updated = sqlx::query_as::<_, Job>( // [M] Cập nhật trạng thái mới, giải phóng Worker và lưu last_error
        r#"
        UPDATE jobs
        SET status = ?1,
            worker_id = NULL,
            lease_until = NULL,
            run_after = ?2,
            last_error = ?3
        WHERE id = ?4 AND status = 'running' AND worker_id = ?5
        RETURNING id, job_type, payload, status, attempts, max_attempts, worker_id, lease_until, run_after, last_error, created_at
        "#, // [M] Ghi nhận trạng thái retry hoặc dead và trả bản ghi mới nhất
    )
    .bind(next_status) // [M] Gán ?1 (pending hoặc dead)
    .bind(run_after) // [M] Gán ?2 (mốc thời gian được phép claim lại)
    .bind(err_msg) // [M] Gán ?3 (thông báo lỗi)
    .bind(id) // [M] Gán ?4 (id)
    .bind(worker_id) // [M] Gán ?5 (worker_id)
    .fetch_one(&mut *tx) // [M] Lấy bản ghi sau khi cập nhật
    .await;

    match updated { // [M] Chốt transaction và trả kết quả
        Ok(job) => {
            if let Err(e) = tx.commit().await { // [M] Ghi thay đổi xuống file jobs.db
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({ "error": format!("Loi commit DB: {}", e) })),
                )
                    .into_response();
            }
            (StatusCode::OK, Json(job)).into_response() // [M] Trả 200 OK kèm job đã cập nhật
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
        "#, // [M] Bổ sung run_after và last_error cho bảng tạo mới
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

    sqlx::query("ALTER TABLE jobs ADD COLUMN run_after INTEGER NOT NULL DEFAULT 0") // [M] Bổ sung run_after nếu dùng lại jobs.db cũ
        .execute(&pool) // [M] Thực thi migration nhẹ
        .await // [M] Chờ kết quả
        .ok(); // [M] Bỏ qua nếu cột đã tồn tại

    sqlx::query("ALTER TABLE jobs ADD COLUMN last_error TEXT") // [M] Bổ sung last_error nếu dùng lại jobs.db cũ
        .execute(&pool) // [M] Thực thi migration nhẹ
        .await // [M] Chờ kết quả
        .ok(); // [M] Bỏ qua nếu cột đã tồn tại

    let app = Router::new()
        .route("/jobs", get(list_jobs).post(enqueue_job))
        .route("/jobs/claim", post(claim_job))
        .route("/jobs/{id}/ack", post(ack_job)) // [M] Đăng ký route báo hoàn thành job
        .route("/jobs/{id}/fail", post(fail_job)) // [M] Đăng ký route báo lỗi và hẹn thử lại
        .with_state(pool);

    let listener = TcpListener::bind("127.0.0.1:3000").await.unwrap();
    println!("Job Queue Server dang chay tai http://127.0.0.1:3000");
    axum::serve(listener, app).await.unwrap();
}

// 2. Chạy và kiểm tra ack, backoff và dead
// Terminal 1:

// PowerShell


// cd D:\A_Self_Proj\learn_os\proj_RustWeb\proj2_Realtime_socket_sse\job-queue-server
// cargo run
// Terminal 2:

// PowerShell


// # 1. Tạo job thử nghiệm với max_attempts = 2, claim rồi báo ACK -> completed
// $j1 = Invoke-RestMethod -Uri "http://127.0.0.1:3000/jobs" -Method Post -ContentType "application/json" -Body '{"job_type": "send_report", "payload": {"ok": true}, "max_attempts": 2}'
// $c1 = Invoke-RestMethod -Uri "http://127.0.0.1:3000/jobs/claim" -Method Post -ContentType "application/json" -Body '{"worker_id": "rust-worker-01"}'
// Invoke-RestMethod -Uri "http://127.0.0.1:3000/jobs/$($c1.id)/ack" -Method Post -ContentType "application/json" -Body '{"worker_id": "rust-worker-01"}'

// # 2. Tạo job thứ 2 (max_attempts = 2), claim rồi báo FAIL lần 1 -> pending kèm trễ 2s
// $j2 = Invoke-RestMethod -Uri "http://127.0.0.1:3000/jobs" -Method Post -ContentType "application/json" -Body '{"job_type": "sync_node", "payload": {"host": "node-1"}, "max_attempts": 2}'
// $c2 = Invoke-RestMethod -Uri "http://127.0.0.1:3000/jobs/claim" -Method Post -ContentType "application/json" -Body '{"worker_id": "rust-worker-01"}'
// Invoke-RestMethod -Uri "http://127.0.0.1:3000/jobs/$($c2.id)/fail" -Method Post -ContentType "application/json" -Body '{"worker_id": "rust-worker-01", "error": "timeout ket noi"}'

// # 3. Đợi 3 giây cho qua mốc run_after, claim lại (attempts = 2) rồi báo FAIL lần 2 -> dead
// Start-Sleep -Seconds 3
// $c2_retry = Invoke-RestMethod -Uri "http://127.0.0.1:3000/jobs/claim" -Method Post -ContentType "application/json" -Body '{"worker_id": "rust-worker-02"}'
// Invoke-RestMethod -Uri "http://127.0.0.1:3000/jobs/$($c2_retry.id)/fail" -Method Post -ContentType "application/json" -Body '{"worker_id": "rust-worker-02", "error": "host khong phan hoi"}'
// Kiểm tra output: bản ghi đầu chuyển sang status = "completed", bản ghi sau qua lần fail đầu trở về status = "pending" kèm run_after lớn hơn hiện tại 2 giây, và sau lần fail thứ hai chuyển sang status = "dead" với last_error = "host khong phan hoi". Xong báo mình để sang Bước 4 (bước cuối của job-queue-server): Tác vụ nền thu hồi các job treo quá hạn lease_until.

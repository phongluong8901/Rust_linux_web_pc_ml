// Sang Bước 3 (bước cuối của job-queue-web): Giao diện Web Dashboard (GET /) theo dõi tiến độ theo thời gian thực.

// Ta thêm GET / trả về trang Web trực quan (giống giao diện Sidekiq/BullMQ):

// Tự động cập nhật trạng thái bảng Job mỗi 1 giây (đếm tổng pending, running, done, dlq).

// Form đẩy job mới kèm 3 nút bắn nhanh (Job thường, Job flaky, Job fail) để dễ quan sát Exponential Backoff.

// Nút Retry ngay trên từng dòng job bị rơi vào dlq để hồi sinh lại hàng đợi chỉ bằng 1 cú click.

use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::Html, // [M] Trả về giao diện Web Dashboard
    routing::{get, post},
    Json, Router,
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
    status: String,     // pending | running | done | dlq
    attempts: i64,
    max_attempts: i64,
    run_at: i64,
    created_at: i64,
    last_error: Option<String>,
}

#[derive(Deserialize)]
struct CreateJobReq {
    job_type: String,
    payload: String,
    max_attempts: Option<i64>,
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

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

// [M] Giao diện Web Dashboard theo dõi hàng đợi & Retry DLQ
async fn dashboard_page() -> Html<&'static str> {
    Html(r##"<!DOCTYPE html>
<html lang="vi">
<head>
  <meta charset="UTF-8">
  <title>job-queue-web | Dashboard</title>
  <style>
    body { font-family: system-ui, sans-serif; max-width: 980px; margin: 24px auto; padding: 0 16px; background: #f8fafc; color: #0f172a; }
    .stats { display: grid; grid-template-columns: repeat(4, 1fr); gap: 12px; margin-bottom: 18px; }
    .stat-card { background: #fff; border: 1px solid #e2e8f0; border-radius: 8px; padding: 12px 16px; }
    .stat-card .num { font-size: 24px; font-weight: 700; margin-top: 4px; }
    .form-box { background: #fff; border: 1px solid #e2e8f0; border-radius: 8px; padding: 14px; margin-bottom: 18px; display: flex; gap: 8px; flex-wrap: wrap; align-items: center; }
    input { padding: 8px 10px; border: 1px solid #cbd5e1; border-radius: 6px; font-size: 14px; }
    button { background: #2563eb; color: #fff; border: none; padding: 8px 14px; border-radius: 6px; cursor: pointer; font-weight: 600; font-size: 13px; }
    button:hover { background: #1d4ed8; }
    button.warn { background: #d97706; }
    button.danger { background: #dc2626; }
    button.retry { background: #059669; padding: 4px 10px; font-size: 12px; }
    table { width: 100%; border-collapse: collapse; background: #fff; border-radius: 8px; overflow: hidden; border: 1px solid #e2e8f0; font-size: 14px; }
    th, td { padding: 10px 12px; text-align: left; border-bottom: 1px solid #e2e8f0; }
    th { background: #f1f5f9; font-weight: 600; color: #334155; }
    .badge { padding: 3px 8px; border-radius: 999px; font-size: 12px; font-weight: 600; }
    .pending { background: #fef3c7; color: #92400e; }
    .running { background: #dbeafe; color: #1e40af; }
    .done { background: #dcfce7; color: #166534; }
    .dlq { background: #fee2e2; color: #991b1b; }
    .err { color: #b91c1c; font-size: 12px; }
  </style>
</head>
<body>
  <h2>job-queue-web — Background Job Queue &amp; DLQ Dashboard</h2>

  <div class="stats">
    <div class="stat-card"><div>Pending</div><div class="num" id="c-pending">0</div></div>
    <div class="stat-card"><div>Running</div><div class="num" id="c-running">0</div></div>
    <div class="stat-card"><div>Done</div><div class="num" id="c-done">0</div></div>
    <div class="stat-card"><div>DLQ (Failed)</div><div class="num" style="color:#dc2626" id="c-dlq">0</div></div>
  </div>

  <div class="form-box">
    <input id="jobType" value="send_email" placeholder="job_type" />
    <input id="payload" value="user@test.com" placeholder="payload" style="flex:1;min-width:180px" />
    <button onclick="pushJob()">Day Job</button>
    <button class="warn" onclick="quickJob('sync_data','flaky_order')">+ Test Flaky (Retry 1 lan)</button>
    <button class="danger" onclick="quickJob('charge_card','fail_payment')">+ Test Fail (Vao DLQ)</button>
  </div>

  <table>
    <thead>
      <tr>
        <th>ID</th>
        <th>Type</th>
        <th>Payload</th>
        <th>Status</th>
        <th>Attempts</th>
        <th>Last Error</th>
        <th>Action</th>
      </tr>
    </thead>
    <tbody id="tbody"></tbody>
  </table>

  <script>
    async function loadJobs() {
      const res = await fetch("/jobs");
      if (!res.ok) return;
      const jobs = await res.json();

      const counts = { pending: 0, running: 0, done: 0, dlq: 0 };
      jobs.forEach(j => { if (counts[j.status] !== undefined) counts[j.status]++; });

      document.getElementById("c-pending").textContent = counts.pending;
      document.getElementById("c-running").textContent = counts.running;
      document.getElementById("c-done").textContent = counts.done;
      document.getElementById("c-dlq").textContent = counts.dlq;

      document.getElementById("tbody").innerHTML = jobs.map(j => `
        <tr>
          <td>#${j.id}</td>
          <td><b>${j.job_type}</b></td>
          <td>${j.payload}</td>
          <td><span class="badge ${j.status}">${j.status.toUpperCase()}</span></td>
          <td>${j.attempts} / ${j.max_attempts}</td>
          <td class="err">${j.last_error || "-"}</td>
          <td>${j.status === "dlq" ? `<button class="retry" onclick="retryJob(${j.id})">Retry</button>` : ""}</td>
        </tr>
      `).join("");
    }

    async function pushJob() {
      const job_type = document.getElementById("jobType").value.trim();
      const payload = document.getElementById("payload").value.trim();
      if (!job_type || !payload) return;
      await fetch("/jobs", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ job_type, payload })
      });
      loadJobs();
    }

    async function quickJob(job_type, payload) {
      await fetch("/jobs", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ job_type, payload })
      });
      loadJobs();
    }

    async function retryJob(id) {
      await fetch(`/jobs/${id}/retry`, { method: "POST" });
      loadJobs();
    }

    loadJobs();
    setInterval(loadJobs, 1000); // Tự động làm mới Dashboard mỗi 1 giây
  </script>
</body>
</html>"##)
}

async fn execute_job(job: &Job) -> Result<(), String> {
    tokio::time::sleep(Duration::from_secs(1)).await;

    if job.payload.contains("fail") {
        return Err("Loi ket noi dich vu ben ngoai (Timeout)".to_string());
    }

    if job.payload.contains("flaky") && job.attempts == 1 {
        return Err("Loi mang tam thoi o lan thu 1".to_string());
    }

    Ok(())
}

async fn run_worker(worker_id: usize, pool: SqlitePool) {
    println!("[Worker #{worker_id}] San sang nhan viec...");
    loop {
        let now = now_secs();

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
                        if job.attempts < job.max_attempts {
                            let delay = 2_i64.pow(job.attempts as u32);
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
        .route("/", get(dashboard_page))            // [M] Giao diện Web Dashboard
        .route("/jobs", post(enqueue_job).get(list_jobs))
        .route("/dlq", get(list_dlq))
        .route("/jobs/{id}/retry", post(retry_job))
        .with_state(pool);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:18083")
        .await
        .unwrap();
    println!("[job-queue-web] Dashboard dang chay tai http://127.0.0.1:18083");
    axum::serve(listener, app).await.unwrap();
}

// 2. Chạy và trải nghiệm Dashboard
// Tắt bản cũ (Ctrl + C) rồi chạy lại:

// PowerShell


// cargo run
// Mở trình duyệt tại [http://127.0.0.1:18083](http://127.0.0.1:18083):

// Bấm thử + Test Flaky (Retry 1 lan) để thấy nó báo lỗi lần 1, lùi 2 giây rồi tự chuyển xanh DONE ở lần 2.

// Bấm + Test Fail (Vao DLQ) để thấy nó chạy đủ 3 lần (2s → 4s) rồi nhảy sang DLQ kèm nút Retry màu xanh lá.

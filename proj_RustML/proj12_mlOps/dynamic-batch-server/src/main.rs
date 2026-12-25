use axum::extract::State;
use axum::routing::{get, post};
use axum::{Json, Router};
use ort::session::Session;
use ort::value::TensorRef;
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, oneshot};

#[derive(Deserialize)]
struct InferRequest {
    features: Vec<f32>,
}

#[derive(Serialize)]
struct InferResponse {
    scores: Vec<f32>,
    batch_size: usize,
    latency_ms: f64,
}

struct BatchJob {
    features: Vec<f32>,
    respond_to: oneshot::Sender<Result<(Vec<f32>, usize), String>>,
}

struct ServerMetrics {
    total_requests: AtomicU64,
    total_batches: AtomicU64,
}

#[derive(Clone)]
struct AppState {
    tx: mpsc::Sender<BatchJob>,
    metrics: Arc<ServerMetrics>,
}

fn run_batch_model(
    session: &mut Option<Session>,
    flat_inputs: &[f32],
    batch_size: usize,
    dim: usize,
    num_classes: usize,
) -> Result<Vec<f32>, String> {
    if let Some(sess) = session.as_mut() {
        let input_ref = TensorRef::from_array_view(([batch_size, dim], flat_inputs))
            .map_err(|e| format!("TensorRef error: {e}"))?;
        let outputs = sess
            .run(ort::inputs!["input" => input_ref])
            .map_err(|e| format!("ORT run error: {e}"))?;
        let (_, data) = outputs[0]
            .try_extract_tensor::<f32>()
            .map_err(|e| format!("Extract error: {e}"))?;
        Ok(data.to_vec())
    } else {
        // Fallback tuyến tính theo batch để kiểm chứng dynamic batching
        let mut out = Vec::with_capacity(batch_size * num_classes);
        for b in 0..batch_size {
            let row = &flat_inputs[b * dim..(b + 1) * dim];
            for c in 0..num_classes {
                let weight = ((c + 1) as f32) * 0.15;
                let sum: f32 = row
                    .iter()
                    .enumerate()
                    .map(|(i, &x)| x * (0.1 + ((i + c) % 5) as f32 * 0.05))
                    .sum();
                out.push((sum * weight).tanh());
            }
        }
        Ok(out)
    }
}

async fn batcher_worker(
    mut rx: mpsc::Receiver<BatchJob>,
    metrics: Arc<ServerMetrics>,
    max_batch_size: usize,
    batch_window: Duration,
    model_path: String,
) {
    let mut session: Option<Session> = if Path::new(&model_path).exists() {
        match ort::init().build().and_then(|env| {
            Session::builder(&env)?.commit_from_file(&model_path)
        }) {
            Ok(s) => {
                println!("[ORT] Da nap '{model_path}'");
                Some(s)
            }
            Err(e) => {
                eprintln!("[ORT WARN] Khong nap duoc '{model_path}': {e} -> dung fallback");
                None
            }
        }
    } else {
        println!("[BATCHER] Khong thay '{model_path}', chay che do fallback");
        None
    };

    let num_classes = 3usize;

    while let Some(first_job) = rx.recv().await {
        let mut batch = vec![first_job];
        let deadline = tokio::time::Instant::now() + batch_window;

        while batch.len() < max_batch_size {
            match tokio::time::timeout_at(deadline, rx.recv()).await {
                Ok(Some(job)) => batch.push(job),
                _ => break,
            }
        }

        let batch_size = batch.len();
        let dim = batch[0].features.len().max(1);
        let mut flat_inputs = Vec::with_capacity(batch_size * dim);
        for job in &batch {
            if job.features.len() == dim {
                flat_inputs.extend_from_slice(&job.features);
            } else {
                let mut padded = vec![0.0f32; dim];
                let copy_len = job.features.len().min(dim);
                padded[..copy_len].copy_from_slice(&job.features[..copy_len]);
                flat_inputs.extend_from_slice(&padded);
            }
        }

        let result = run_batch_model(&mut session, &flat_inputs, batch_size, dim, num_classes);

        metrics
            .total_requests
            .fetch_add(batch_size as u64, Ordering::Relaxed);
        metrics.total_batches.fetch_add(1, Ordering::Relaxed);

        match result {
            Ok(flat_out) => {
                for (i, job) in batch.into_iter().enumerate() {
                    let slice = flat_out[i * num_classes..(i + 1) * num_classes].to_vec();
                    let _ = job.respond_to.send(Ok((slice, batch_size)));
                }
            }
            Err(err) => {
                for job in batch {
                    let _ = job.respond_to.send(Err(err.clone()));
                }
            }
        }
    }
}

async fn infer_handler(
    State(state): State<AppState>,
    Json(req): Json<InferRequest>,
) -> Result<Json<InferResponse>, (axum::http::StatusCode, String)> {
    let t0 = Instant::now();
    let (tx, rx) = oneshot::channel();
    state
        .tx
        .send(BatchJob {
            features: req.features,
            respond_to: tx,
        })
        .await
        .map_err(|_| (axum::http::StatusCode::SERVICE_UNAVAILABLE, "Batcher closed".into()))?;

    let (scores, batch_size) = rx
        .await
        .map_err(|_| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, "Worker dropped".into()))?
        .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e))?;

    Ok(Json(InferResponse {
        scores,
        batch_size,
        latency_ms: t0.elapsed().as_secs_f64() * 1000.0,
    }))
}

async fn stats_handler(State(state): State<AppState>) -> String {
    let reqs = state.metrics.total_requests.load(Ordering::Relaxed);
    let batches = state.metrics.total_batches.load(Ordering::Relaxed);
    let avg_batch = if batches > 0 {
        reqs as f64 / batches as f64
    } else {
        0.0
    };
    format!("requests={reqs} batches={batches} avg_batch_size={avg_batch:.2}\n")
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let (tx, rx) = mpsc::channel::<BatchJob>(1024);
    let metrics = Arc::new(ServerMetrics {
        total_requests: AtomicU64::new(0),
        total_batches: AtomicU64::new(0),
    });

    tokio::spawn(batcher_worker(
        rx,
        Arc::clone(&metrics),
        32,
        Duration::from_millis(15),
        "model.onnx".to_string(),
    ));

    let state = AppState { tx, metrics };
    let app = Router::new()
        .route("/infer", post(infer_handler))
        .route("/stats", get(stats_handler))
        .with_state(state);

    let addr = "127.0.0.1:3000";
    let listener = tokio::net::TcpListener::bind(addr).await?;
    println!("================ DYNAMIC-BATCH-SERVER ================");
    println!("Listening on http://{addr} (window=15ms, max_batch=32)");
    println!("POST /infer  |  GET /stats");
    println!("======================================================");

    axum::serve(listener, app).await?;
    Ok(())
}


// 4. Chạy và kiểm chứng trên PowerShell
// # Terminal 1: Khởi động server
// cargo run --release

// # Terminal 2: Bắn 32 request đồng thời để kiểm tra gom batch
// 1..32 | ForEach-Object -Parallel {
//     Invoke-RestMethod -Method Post -Uri "http://127.0.0.1:3000/infer" `
//         -ContentType "application/json" `
//         -Body '{"features":[0.1,0.5,-0.2,0.8,0.3,0.9,0.0,0.4]}'
// }
// Invoke-RestMethod "http://127.0.0.1:3000/stats"
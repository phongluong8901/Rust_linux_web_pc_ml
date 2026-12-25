use arc_swap::ArcSwap;
use inference::v1::inference_worker_client::InferenceWorkerClient;
use inference::v1::inference_worker_server::{InferenceWorker, InferenceWorkerServer};
use inference::v1::{
    PredictRequest, PredictResponse, ReloadRequest, ReloadResponse, TrafficSplitRequest,
};
use ort::session::Session;
use ort::value::TensorRef;
use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Instant;
use tokio::sync::RwLock;
use tonic::transport::Server;
use tonic::{Request, Response, Status};

pub mod inference {
    pub mod v1 {
        tonic::include_proto!("inference.v1");
    }
}

struct ModelSlot {
    version: String,
    scale: f32,
    session: Option<std::sync::Mutex<Session>>,
    calls: AtomicU64,
}

impl ModelSlot {
    fn load(version: String, onnx_path: &str, scale: f32) -> Result<Self, String> {
        let session = if Path::new(onnx_path).exists() {
            let env = ort::init().build().map_err(|e| e.to_string())?;
            let sess = Session::builder(&env)
                .map_err(|e| e.to_string())?
                .commit_from_file(onnx_path)
                .map_err(|e| e.to_string())?;
            Some(std::sync::Mutex::new(sess))
        } else {
            None
        };
        Ok(Self {
            version,
            scale,
            session,
            calls: AtomicU64::new(0),
        })
    }

    fn predict(&self, features: &[f32]) -> Result<Vec<f32>, String> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        if let Some(mtx) = &self.session {
            let mut sess = mtx.lock().map_err(|_| "Session lock poisoned".to_string())?;
            let dims = [1usize, features.len().max(1)];
            let input_ref =
                TensorRef::from_array_view((dims, features)).map_err(|e| e.to_string())?;
            let outputs = sess
                .run(ort::inputs!["input" => input_ref])
                .map_err(|e| e.to_string())?;
            let (_, data) = outputs[0]
                .try_extract_tensor::<f32>()
                .map_err(|e| e.to_string())?;
            Ok(data.to_vec())
        } else {
            // Fallback tính điểm theo phiên bản để kiểm chứng A/B routing
            let sum: f32 = features.iter().sum();
            Ok(vec![
                (sum * 0.12 * self.scale).tanh(),
                (sum * -0.08 * self.scale).tanh(),
            ])
        }
    }
}

struct RegistrySnapshot {
    versions: HashMap<String, Arc<ModelSlot>>,
    v2_ratio: f32,
}

struct WorkerService {
    registry: Arc<ArcSwap<RegistrySnapshot>>,
    write_lock: Arc<RwLock<()>>,
    rr_counter: AtomicU64,
}

#[tonic::async_trait]
impl InferenceWorker for WorkerService {
    async fn predict(
        &self,
        request: Request<PredictRequest>,
    ) -> Result<Response<PredictResponse>, Status> {
        let t0 = Instant::now();
        let req = request.into_inner();
        let snap = self.registry.load();

        let slot = if !req.version.is_empty() {
            snap.versions
                .get(&req.version)
                .cloned()
                .ok_or_else(|| Status::not_found(format!("Unknown version '{}'", req.version)))?
        } else {
            let tick = self.rr_counter.fetch_add(1, Ordering::Relaxed);
            let bucket = ((tick % 100) as f32) / 100.0;
            let pick_v2 = bucket < snap.v2_ratio && snap.versions.contains_key("v2");
            if pick_v2 {
                snap.versions["v2"].clone()
            } else {
                snap.versions
                    .get("v1")
                    .or_else(|| snap.versions.values().next())
                    .cloned()
                    .ok_or_else(|| Status::failed_precondition("No models loaded"))?
            }
        };

        let scores = slot.predict(&req.features).map_err(Status::internal)?;
        Ok(Response::new(PredictResponse {
            version_used: slot.version.clone(),
            scores,
            latency_ms: t0.elapsed().as_secs_f64() * 1000.0,
        }))
    }

    async fn reload_model(
        &self,
        request: Request<ReloadRequest>,
    ) -> Result<Response<ReloadResponse>, Status> {
        let _guard = self.write_lock.write().await;
        let req = request.into_inner();
        let scale = if req.weight_scale.abs() < 1e-6 {
            1.0
        } else {
            req.weight_scale
        };
        let new_slot = Arc::new(
            ModelSlot::load(req.version.clone(), &req.onnx_path, scale)
                .map_err(Status::internal)?,
        );

        let cur = self.registry.load();
        let mut next_map = cur.versions.clone();
        next_map.insert(req.version.clone(), new_slot);

        self.registry.store(Arc::new(RegistrySnapshot {
            versions: next_map,
            v2_ratio: cur.v2_ratio,
        }));

        Ok(Response::new(ReloadResponse {
            ok: true,
            message: format!("Hot-reloaded version '{}' from '{}'", req.version, req.onnx_path),
        }))
    }

    async fn set_traffic_split(
        &self,
        request: Request<TrafficSplitRequest>,
    ) -> Result<Response<ReloadResponse>, Status> {
        let _guard = self.write_lock.write().await;
        let ratio = request.into_inner().v2_ratio.clamp(0.0, 1.0);
        let cur = self.registry.load();
        self.registry.store(Arc::new(RegistrySnapshot {
            versions: cur.versions.clone(),
            v2_ratio: ratio,
        }));
        Ok(Response::new(ReloadResponse {
            ok: true,
            message: format!("Updated A/B split: v2_ratio={ratio:.2}"),
        }))
    }
}

async fn run_smoke_client(addr: &str) -> Result<(), Box<dyn std::error::Error>> {
    let endpoint = format!("http://{addr}");
    let mut client = InferenceWorkerClient::connect(endpoint).await?;

    // Hot-reload v2 và đặt A/B split 30% v2
    let r1 = client
        .reload_model(ReloadRequest {
            version: "v2".into(),
            onnx_path: "model_v2.onnx".into(),
            weight_scale: 1.4,
        })
        .await?
        .into_inner();
    println!("[CLIENT] {}", r1.message);

    let r2 = client
        .set_traffic_split(TrafficSplitRequest { v2_ratio: 0.3 })
        .await?
        .into_inner();
    println!("[CLIENT] {}", r2.message);

    let mut v1_hits = 0usize;
    let mut v2_hits = 0usize;
    for i in 0..10 {
        let resp = client
            .predict(PredictRequest {
                model_name: "classifier".into(),
                version: String::new(),
                features: vec![0.2 * i as f32, -0.5, 1.1, 0.4],
            })
            .await?
            .into_inner();
        if resp.version_used == "v2" {
            v2_hits += 1;
        } else {
            v1_hits += 1;
        }
    }
    println!("[CLIENT] 10 requests -> v1={v1_hits}, v2={v2_hits}");
    Ok(())
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let addr = "127.0.0.1:50051";
    let is_client = std::env::args().any(|a| a == "--client");

    if is_client {
        run_smoke_client(addr).await?;
        return Ok(());
    }

    let mut initial = HashMap::new();
    initial.insert(
        "v1".to_string(),
        Arc::new(ModelSlot::load("v1".into(), "model_v1.onnx", 1.0)?),
    );

    let service = WorkerService {
        registry: Arc::new(ArcSwap::from_pointee(RegistrySnapshot {
            versions: initial,
            v2_ratio: 0.0,
        })),
        write_lock: Arc::new(RwLock::new(())),
        rr_counter: AtomicU64::new(0),
    };

    println!("================ GRPC-INFERENCE-WORKER ================");
    println!("gRPC listening on {addr} (hot-reload + A/B routing)");
    println!("Chay smoke test: cargo run --release -- --client");
    println!("=======================================================");

    Server::builder()
        .add_service(InferenceWorkerServer::new(service))
        .serve(addr.parse()?)
        .await?;
    Ok(())
}


// 5. Chạy và kiểm chứng
// # Terminal 1: Khởi động gRPC Worker
// cargo run --release

// # Terminal 2: Chạy client nạp nóng v2 + chia 30% A/B traffic
// cargo run --release -- --client

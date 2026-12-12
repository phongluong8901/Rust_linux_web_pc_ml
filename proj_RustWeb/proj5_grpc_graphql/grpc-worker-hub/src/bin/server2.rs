use std::time::Duration;                                   // [M] Định nghĩa khoảng nghỉ 1 giây
use tokio::sync::mpsc;                                     // [M] Kênh truyền dữ liệu bất đồng bộ giữa task nền và gRPC stream
use tokio_stream::wrappers::ReceiverStream;                // [M] Chuyển mpsc::Receiver thành Stream chuẩn cho tonic
use tonic::{transport::Server, Request, Response, Status};

pub mod worker {
    tonic::include_proto!("worker");
}

use worker::worker_hub_server::{WorkerHub, WorkerHubServer};
use worker::{HeartbeatReq, HeartbeatResp, MetricEvent, MetricsReq}; // [M] Nhập thêm 2 struct mới sinh từ .proto

#[derive(Default)]
pub struct MyWorkerHub;

#[tonic::async_trait]
impl WorkerHub for MyWorkerHub {
    async fn send_heartbeat(
        &self,
        request: Request<HeartbeatReq>,
    ) -> Result<Response<HeartbeatResp>, Status> {
        let req = request.into_inner();
        println!(
            "[Master] Nhan heartbeat tu '{}' | CPU: {}% | RAM: {} MB",
            req.worker_id, req.cpu_percent, req.ram_mb
        );

        let reply = HeartbeatResp {
            ok: true,
            message: format!("Master da ghi nhan worker '{}'", req.worker_id),
        };
        Ok(Response::new(reply))
    }

    type StreamMetricsStream = ReceiverStream<Result<MetricEvent, Status>>; // [M] Kiểu luồng trả về cho Server Streaming

    async fn stream_metrics( // [M] Handler đẩy luồng metrics liên tục về Client
        &self,
        request: Request<MetricsReq>,
    ) -> Result<Response<Self::StreamMetricsStream>, Status> {
        let worker_id = request.into_inner().worker_id;
        println!("[Master] Bat dau stream metrics cho '{}'", worker_id);

        let (tx, rx) = mpsc::channel(8); // [M] Tạo kênh đệm 8 phần tử

        tokio::spawn(async move { // [M] Chạy task nền đẩy từng gói tin vào kênh
            for seq in 1..=5 {
                let event = MetricEvent {
                    worker_id: worker_id.clone(),
                    seq,
                    cpu_percent: 20 + seq * 12,
                    log: format!("Tick #{seq}: he thong hoat dong on dinh"),
                };
                if tx.send(Ok(event)).await.is_err() { // [M] Nếu Client ngắt kết nối giữa chừng thì dừng task
                    println!("[Master] Client da ngat ket noi stream.");
                    break;
                }
                tokio::time::sleep(Duration::from_secs(1)).await; // [M] Đẩy 1 gói mỗi giây
            }
            println!("[Master] Hoan tat stream metrics cho '{}'", worker_id);
        });

        Ok(Response::new(ReceiverStream::new(rx))) // [M] Trả đầu đọc rx về cho tonic gửi dần qua HTTP/2
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let addr = "127.0.0.1:50051".parse()?;
    let hub = MyWorkerHub::default();

    println!("gRPC WorkerHub Server dang chay tai {}", addr);
    Server::builder()
        .add_service(WorkerHubServer::new(hub))
        .serve(addr)
        .await?;

    Ok(())
}
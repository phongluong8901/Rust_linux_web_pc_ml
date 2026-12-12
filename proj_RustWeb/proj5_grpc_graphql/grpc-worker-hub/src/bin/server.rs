use std::time::Duration;
use tokio::sync::mpsc;
use tokio_stream::wrappers::ReceiverStream;
use tonic::{transport::Server, Request, Response, Status, Streaming}; // [M] Thêm Streaming để đọc luồng từ Client gửi lên

pub mod worker {
    tonic::include_proto!("worker");
}

use worker::worker_hub_server::{WorkerHub, WorkerHubServer};
use worker::{HeartbeatReq, HeartbeatResp, MasterCmd, MetricEvent, MetricsReq, WorkerMsg}; // [M] Nhập thêm MasterCmd, WorkerMsg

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

    type StreamMetricsStream = ReceiverStream<Result<MetricEvent, Status>>;

    async fn stream_metrics(
        &self,
        request: Request<MetricsReq>,
    ) -> Result<Response<Self::StreamMetricsStream>, Status> {
        let worker_id = request.into_inner().worker_id;
        println!("[Master] Bat dau stream metrics cho '{}'", worker_id);

        let (tx, rx) = mpsc::channel(8);

        tokio::spawn(async move {
            for seq in 1..=5 {
                let event = MetricEvent {
                    worker_id: worker_id.clone(),
                    seq,
                    cpu_percent: 20 + seq * 12,
                    log: format!("Tick #{seq}: he thong hoat dong on dinh"),
                };
                if tx.send(Ok(event)).await.is_err() {
                    println!("[Master] Client da ngat ket noi stream.");
                    break;
                }
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
            println!("[Master] Hoan tat stream metrics cho '{}'", worker_id);
        });

        Ok(Response::new(ReceiverStream::new(rx)))
    }

    type CommandChannelStream = ReceiverStream<Result<MasterCmd, Status>>; // [M] Kiểu luồng trả lệnh về cho Worker

    async fn command_channel( // [M] Handler giao tiếp 2 chiều song song với Worker
        &self,
        request: Request<Streaming<WorkerMsg>>, // [M] Đầu vào là một luồng tin nhắn liên tục từ Worker
    ) -> Result<Response<Self::CommandChannelStream>, Status> {
        let mut in_stream = request.into_inner(); // [M] Luồng đọc dữ liệu Worker gửi lên
        let (tx, rx) = mpsc::channel(8);          // [M] Kênh đẩy lệnh từ Master xuống Worker

        tokio::spawn(async move {
            let mut cmd_seq = 1;
            while let Ok(Some(msg)) = in_stream.message().await { // [M] Đọc từng tin nhắn Worker gửi lên
                println!("[Master] <- Worker '{}' bao: {}", msg.worker_id, msg.status);

                let action = match msg.status.as_str() { // [M] Dựa vào báo cáo của Worker để giao lệnh tiếp theo
                    "READY" => "RUN_SCAN_DISK",
                    "DONE_SCAN" => "SYNC_LOGS",
                    _ => "SLEEP",
                };

                let cmd = MasterCmd {
                    cmd_id: format!("cmd-{cmd_seq}"),
                    action: action.to_string(),
                };
                cmd_seq += 1;

                println!("[Master] -> Giao lenh {} ({}) cho '{}'", cmd.cmd_id, cmd.action, msg.worker_id);
                if tx.send(Ok(cmd)).await.is_err() { // [M] Gửi lệnh ngược lại cho Worker
                    break;
                }
            }
            println!("[Master] Kenh 2 chieu da dong.");
        });

        Ok(Response::new(ReceiverStream::new(rx)))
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
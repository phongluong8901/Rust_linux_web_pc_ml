use tonic::{transport::Server, Request, Response, Status};

pub mod worker { // Nhúng đoạn code Rust mà build.rs vừa sinh ra từ worker.proto
    tonic::include_proto!("worker");
}

use worker::worker_hub_server::{WorkerHub, WorkerHubServer};
use worker::{HeartbeatReq, HeartbeatResp};

#[derive(Default)]
pub struct MyWorkerHub; // Struct triển khai logic cho service WorkerHub

#[tonic::async_trait] // Macro cho phép viết hàm async bên trong trait
impl WorkerHub for MyWorkerHub {
    async fn send_heartbeat(
        &self,
        request: Request<HeartbeatReq>, // Dữ liệu client gửi lên được bọc trong tonic::Request
    ) -> Result<Response<HeartbeatResp>, Status> {
        let req = request.into_inner(); // Mở lớp bọc để lấy struct HeartbeatReq
        println!(
            "[Master] Nhan heartbeat tu '{}' | CPU: {}% | RAM: {} MB",
            req.worker_id, req.cpu_percent, req.ram_mb
        );

        let reply = HeartbeatResp {
            ok: true,
            message: format!("Master da ghi nhan worker '{}'", req.worker_id),
        };
        Ok(Response::new(reply)) // Trả phản hồi nhị phân về cho Client
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let addr = "127.0.0.1:50051".parse()?; // Cổng chuẩn thường dùng cho gRPC
    let hub = MyWorkerHub::default();

    println!("gRPC WorkerHub Server dang chay tai {}", addr);
    Server::builder()
        .add_service(WorkerHubServer::new(hub)) // Đăng ký service WorkerHub vào Server
        .serve(addr)
        .await?;

    Ok(())
}
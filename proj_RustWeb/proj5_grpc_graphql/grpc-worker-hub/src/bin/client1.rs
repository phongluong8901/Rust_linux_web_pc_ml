pub mod worker {
    tonic::include_proto!("worker");
}

use worker::worker_hub_client::WorkerHubClient;
use worker::HeartbeatReq;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Kết nối tới gRPC Server qua HTTP/2
    let mut client = WorkerHubClient::connect("http://127.0.0.1:50051").await?;

    let req = tonic::Request::new(HeartbeatReq {
        worker_id: "worker-win-01".to_string(),
        cpu_percent: 37,
        ram_mb: 2048,
    });

    // Gọi hàm từ xa (RPC) y như gọi một hàm async bình thường trong Rust
    let response = client.send_heartbeat(req).await?;
    println!("[Worker] Phan hoi tu Master: {:?}", response.into_inner());

    Ok(())
}
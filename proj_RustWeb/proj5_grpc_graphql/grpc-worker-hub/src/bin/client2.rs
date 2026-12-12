pub mod worker {
    tonic::include_proto!("worker");
}

use worker::worker_hub_client::WorkerHubClient;
use worker::{HeartbeatReq, MetricsReq}; // [M] Nhập thêm MetricsReq

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut client = WorkerHubClient::connect("http://127.0.0.1:50051").await?;

    let req = tonic::Request::new(HeartbeatReq {
        worker_id: "worker-win-01".to_string(),
        cpu_percent: 37,
        ram_mb: 2048,
    });
    let response = client.send_heartbeat(req).await?;
    println!("[Worker] Phan hoi tu Master: {:?}", response.into_inner());

    // [M] Gọi Server Streaming RPC để nhận luồng metrics liên tục
    let mut stream = client
        .stream_metrics(MetricsReq {
            worker_id: "worker-win-01".to_string(),
        })
        .await?
        .into_inner(); // [M] Lấy ra đối tượng Streaming<MetricEvent>

    while let Some(event) = stream.message().await? { // [M] Đọc từng gói tin ngay khi Server gửi tới
        println!(
            "[Worker] Nhan stream #{} | CPU: {}% | {}",
            event.seq, event.cpu_percent, event.log
        );
    }
    println!("[Worker] Server da dong stream.");

    Ok(())
}
use std::time::Duration;                    // [M] Giả lập thời gian Worker thực thi lệnh
use tokio::sync::mpsc;                      // [M] Kênh đẩy tin nhắn từ Worker lên Master
use tokio_stream::wrappers::ReceiverStream; // [M] Bọc mpsc thành Stream truyền vào command_channel()

pub mod worker {
    tonic::include_proto!("worker");
}

use worker::worker_hub_client::WorkerHubClient;
use worker::{HeartbeatReq, MetricsReq, WorkerMsg}; // [M] Nhập thêm WorkerMsg

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut client = WorkerHubClient::connect("http://127.0.0.1:50051").await?;

    // 1. Unary RPC
    let req = tonic::Request::new(HeartbeatReq {
        worker_id: "worker-win-01".to_string(),
        cpu_percent: 37,
        ram_mb: 2048,
    });
    let response = client.send_heartbeat(req).await?;
    println!("[Worker] Phan hoi tu Master: {:?}", response.into_inner());

    // 2. Server Streaming RPC
    let mut stream = client
        .stream_metrics(MetricsReq {
            worker_id: "worker-win-01".to_string(),
        })
        .await?
        .into_inner();

    while let Some(event) = stream.message().await? {
        println!(
            "[Worker] Nhan stream #{} | CPU: {}% | {}",
            event.seq, event.cpu_percent, event.log
        );
    }

    // 3. Bidirectional Streaming RPC [M]
    println!("\n--- Bat dau Bidirectional CommandChannel ---");
    let (tx, rx) = mpsc::channel(8); // [M] Tạo kênh gửi WorkerMsg lên Master

    tokio::spawn(async move { // [M] Task gửi lần lượt 3 trạng thái lên Master
        for status in ["READY", "DONE_SCAN", "DONE_SYNC"] {
            let msg = WorkerMsg {
                worker_id: "worker-win-01".to_string(),
                status: status.to_string(),
            };
            println!("[Worker] -> Gui trang thai: {}", msg.status);
            if tx.send(msg).await.is_err() {
                break;
            }
            tokio::time::sleep(Duration::from_secs(1)).await; // [M] Giả lập làm việc 1 giây trước khi báo tiếp
        }
        // [M] Khi task kết thúc, tx tự bị drop -> báo cho Server biết Client đã đóng chiều gửi
    });

    let mut cmd_stream = client
        .command_channel(ReceiverStream::new(rx)) // [M] Truyền luồng gửi vào RPC 2 chiều
        .await?
        .into_inner();

    while let Some(cmd) = cmd_stream.message().await? { // [M] Nhận lệnh Master giao xuống song song
        println!("[Worker] <- Nhan lenh tu Master: [{}] {}", cmd.cmd_id, cmd.action);
    }
    println!("[Worker] Da dong kenh 2 chieu.");

    Ok(())
}
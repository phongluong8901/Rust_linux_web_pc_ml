use std::env; // Đọc tham số dòng lệnh (server / client)
use std::error::Error; // Kiểu lỗi tổng quát Box<dyn Error>
use std::net::SocketAddr; // Địa chỉ IP:Port lắng nghe gRPC
use std::time::Duration; // Tạo nhịp đẩy dữ liệu cho Server Streaming
use tokio::sync::mpsc; // Kênh truyền nội bộ để đẩy từng MetricPoint ra luồng trả về
use tokio::time::sleep; // Ngủ bất đồng bộ giữa các lần phát metric
use tokio_stream::wrappers::ReceiverStream; // Bọc mpsc::Receiver thành Stream chuẩn cho tonic
use tonic::{transport::Server, Request, Response, Status}; // Các kiểu cốt lõi của tonic

// Nhúng toàn bộ code Rust do tonic-build sinh ra từ package "telemetry"
pub mod pb {
    tonic::include_proto!("telemetry");
}

use pb::telemetry_service_client::TelemetryServiceClient; // Client stub tự sinh
use pb::telemetry_service_server::{TelemetryService, TelemetryServiceServer}; // Trait & Server wrapper tự sinh
use pb::{MetricPoint, MetricsRequest, StatusReply, StatusRequest}; // Các message Protobuf tự sinh

// Struct cài đặt logic cho TelemetryService
#[derive(Default)]
struct MyTelemetryService;

#[tonic::async_trait]
impl TelemetryService for MyTelemetryService {
    // 1. Hiện thực Unary RPC: nhận 1 StatusRequest, trả về 1 StatusReply
    async fn get_status(
        &self,
        request: Request<StatusRequest>,
    ) -> Result<Response<StatusReply>, Status> {
        let req = request.into_inner(); // Rút payload Protobuf từ Request wrapper
        println!("[gRPC SERVER | Unary] GetStatus cho node '{}'", req.node_id);

        let reply = StatusReply {
            node_id: req.node_id.clone(),
            healthy: true,
            message: format!("Node '{}' dang hoat dong on dinh (gRPC/HTTP2)", req.node_id),
        };
        Ok(Response::new(reply)) // Đóng gói và gửi trả về Client
    }

    // Khai báo kiểu luồng trả về cho Server Streaming RPC
    type StreamMetricsStream = ReceiverStream<Result<MetricPoint, Status>>;

    // 2. Hiện thực Server Streaming RPC: nhận 1 yêu cầu, đẩy liên tục nhiều MetricPoint
    async fn stream_metrics(
        &self,
        request: Request<MetricsRequest>,
    ) -> Result<Response<Self::StreamMetricsStream>, Status> {
        let req = request.into_inner();
        let count = if req.count == 0 { 5 } else { req.count }; // Mặc định đẩy 5 điểm nếu không truyền
        println!(
            "[gRPC SERVER | ServerStream] Bat dau day {count} metric cho node '{}'",
            req.node_id
        );

        let (tx, rx) = mpsc::channel(16); // Kênh đệm tối đa 16 phần tử tạo backpressure tự nhiên

        // Chạy task nền sinh và đẩy từng MetricPoint xuống Client
        tokio::spawn(async move {
            for seq in 1..=count {
                let point = MetricPoint {
                    seq,
                    cpu_percent: 25.0 + (seq as f32) * 3.5,
                    temp_c: 42.0 + (seq as f32) * 0.8,
                };
                if tx.send(Ok(point)).await.is_err() {
                    // Dừng ngay nếu Client đã chủ động ngắt kết nối
                    println!("[gRPC SERVER | ServerStream] Client da huy luong som.");
                    break;
                }
                sleep(Duration::from_millis(400)).await; // Giả lập nhịp lấy mẫu cảm biến 400ms
            }
        });

        Ok(Response::new(ReceiverStream::new(rx))) // Trả về đầu đọc luồng cho tonic tự stream qua HTTP/2
    }
}

// Chạy gRPC Server
async fn run_server(addr: SocketAddr) -> Result<(), Box<dyn Error>> {
    let service = MyTelemetryService::default();
    println!("[gRPC SERVER] Dang lang nghe HTTP/2 tai http://{addr}");

    Server::builder()
        .add_service(TelemetryServiceServer::new(service)) // Đăng ký service vào gRPC Server
        .serve(addr)
        .await?;
    Ok(())
}

// Chạy gRPC Client gọi thử cả Unary và Server Streaming
async fn run_client(endpoint: &str) -> Result<(), Box<dyn Error>> {
    println!("[gRPC CLIENT] Dang ket noi toi {endpoint}...");
    let mut client = TelemetryServiceClient::connect(endpoint.to_string()).await?;

    // --- Test 1: Unary RPC ---
    let status_resp = client
        .get_status(Request::new(StatusRequest {
            node_id: "orange-pi-01".to_string(),
        }))
        .await?
        .into_inner();
    println!(
        "[CLIENT <- Unary] node={} | healthy={} | msg='{}'\n",
        status_resp.node_id, status_resp.healthy, status_resp.message
    );

    // --- Test 2: Server Streaming RPC ---
    println!("[CLIENT -> ServerStream] Yeu cau 5 diem metric...");
    let mut stream = client
        .stream_metrics(Request::new(MetricsRequest {
            node_id: "orange-pi-01".to_string(),
            count: 5,
        }))
        .await?
        .into_inner();

    // Đọc lần lượt từng gói MetricPoint đẩy về từ Server
    while let Some(point) = stream.message().await? {
        println!(
            "[CLIENT <- ServerStream] #{} | CPU: {:.1}% | Temp: {:.1}°C",
            point.seq, point.cpu_percent, point.temp_c
        );
    }

    println!("\n[DONE] Hoan tat Unary + Server Streaming!");
    Ok(())
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let mode = env::args().nth(1).unwrap_or_else(|| "server".to_string());
    let addr_str = env::args()
        .nth(2)
        .unwrap_or_else(|| "127.0.0.1:19051".to_string());

    match mode.as_str() {
        "server" => {
            let addr: SocketAddr = addr_str.parse()?;
            run_server(addr).await?;
        }
        "client" => {
            let endpoint = format!("http://{addr_str}");
            run_client(&endpoint).await?;
        }
        _ => {
            println!("Cach dung:");
            println!("  Server: cargo run -- server [127.0.0.1:19051]");
            println!("  Client: cargo run -- client [127.0.0.1:19051]");
        }
    }

    Ok(())
}

// 6. Chạy và kiểm tra trên 2 cửa sổ PowerShell
// Terminal 1 (gRPC Server):
// cargo run -- server
// Terminal 2 (gRPC Client):
// cargo run -- client

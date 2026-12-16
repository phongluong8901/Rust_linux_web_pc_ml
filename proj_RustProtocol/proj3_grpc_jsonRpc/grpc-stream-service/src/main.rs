// Sang Bước 3 (bước cuối của grpc-stream-service): gắn gRPC Interceptor ở cả phía Server và Client để xác thực Bearer Token / API Key qua HTTP/2 Metadata — chặn ngay mọi request thiếu hoặc sai token bằng mã UNAUTHENTICATED trước khi chạm tới logic xử lý của 4 hàm RPC.

use std::env;
use std::error::Error;
use std::net::SocketAddr;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::time::sleep;
use tokio_stream::wrappers::ReceiverStream;
use tokio_stream::StreamExt;
use tonic::metadata::MetadataValue; // [M] Kiểu giá trị header HTTP/2 Metadata dùng để đính kèm Bearer Token
use tonic::{
    transport::{Channel, Server}, // [M] Thêm Channel để tạo kết nối gRPC gắn Client Interceptor
    Request, Response, Status, Streaming,
};

pub mod pb {
    tonic::include_proto!("telemetry");
}

use pb::telemetry_service_client::TelemetryServiceClient;
use pb::telemetry_service_server::{TelemetryService, TelemetryServiceServer};
use pb::{
    ControlAck, ControlCommand, MetricPoint, MetricsRequest, StatusReply, StatusRequest,
    UploadSummary,
};

const VALID_TOKEN: &str = "Bearer rust-protocol-secret-2026"; // [M] Token hợp lệ mẫu dùng để đối chiếu trong Interceptor

// [M] Server Interceptor: tự động chạy trước mọi lời gọi RPC (Unary, Server/Client/Bidi Stream)
fn check_auth(req: Request<()>) -> Result<Request<()>, Status> { // [M]
    match req.metadata().get("authorization") { // [M] Đọc header "authorization" từ HTTP/2 Metadata
        Some(t) if t == VALID_TOKEN => Ok(req), // [M] Hợp lệ -> cho phép đi tiếp vào TelemetryService
        Some(_) => { // [M] Có gửi token nhưng sai giá trị
            eprintln!("[AUTH] Tu choi request: sai Bearer token!"); // [M]
            Err(Status::unauthenticated("Token khong hop le")) // [M] Trả mã lỗi gRPC UNAUTHENTICATED (16)
        } // [M]
        None => { // [M] Không gửi header authorization
            eprintln!("[AUTH] Tu choi request: thieu header authorization!"); // [M]
            Err(Status::unauthenticated("Thieu header authorization")) // [M]
        } // [M]
    } // [M]
} // [M]

#[derive(Default)]
struct MyTelemetryService;

#[tonic::async_trait]
impl TelemetryService for MyTelemetryService {
    // 1. Unary RPC
    async fn get_status(
        &self,
        request: Request<StatusRequest>,
    ) -> Result<Response<StatusReply>, Status> {
        let req = request.into_inner();
        println!("[gRPC SERVER | Unary] GetStatus cho node '{}'", req.node_id);

        let reply = StatusReply {
            node_id: req.node_id.clone(),
            healthy: true,
            message: format!("Node '{}' dang hoat dong on dinh (gRPC/HTTP2)", req.node_id),
        };
        Ok(Response::new(reply))
    }

    // 2. Server Streaming RPC
    type StreamMetricsStream = ReceiverStream<Result<MetricPoint, Status>>;

    async fn stream_metrics(
        &self,
        request: Request<MetricsRequest>,
    ) -> Result<Response<Self::StreamMetricsStream>, Status> {
        let req = request.into_inner();
        let count = if req.count == 0 { 5 } else { req.count };
        println!(
            "[gRPC SERVER | ServerStream] Bat dau day {count} metric cho node '{}'",
            req.node_id
        );

        let (tx, rx) = mpsc::channel(16);

        tokio::spawn(async move {
            for seq in 1..=count {
                let point = MetricPoint {
                    seq,
                    cpu_percent: 25.0 + (seq as f32) * 3.5,
                    temp_c: 42.0 + (seq as f32) * 0.8,
                };
                if tx.send(Ok(point)).await.is_err() {
                    println!("[gRPC SERVER | ServerStream] Client da huy luong som.");
                    break;
                }
                sleep(Duration::from_millis(400)).await;
            }
        });

        Ok(Response::new(ReceiverStream::new(rx)))
    }

    // 3. Client Streaming RPC
    async fn upload_telemetry(
        &self,
        request: Request<Streaming<MetricPoint>>,
    ) -> Result<Response<UploadSummary>, Status> {
        let mut in_stream = request.into_inner();
        let mut total_points = 0_u32;
        let mut sum_cpu = 0.0_f32;
        let mut max_temp = f32::MIN;

        while let Some(item) = in_stream.next().await {
            let point = item?;
            println!(
                "[gRPC SERVER | ClientStream] Nhan #{} (CPU {:.1}%, Temp {:.1}C)",
                point.seq, point.cpu_percent, point.temp_c
            );
            total_points += 1;
            sum_cpu += point.cpu_percent;
            if point.temp_c > max_temp {
                max_temp = point.temp_c;
            }
        }

        let avg_cpu = if total_points > 0 { sum_cpu / total_points as f32 } else { 0.0 };
        let max_temp = if total_points > 0 { max_temp } else { 0.0 };

        Ok(Response::new(UploadSummary {
            total_points,
            avg_cpu,
            max_temp,
        }))
    }

    // 4. Bidirectional Streaming RPC
    type LiveControlStream = ReceiverStream<Result<ControlAck, Status>>;

    async fn live_control(
        &self,
        request: Request<Streaming<ControlCommand>>,
    ) -> Result<Response<Self::LiveControlStream>, Status> {
        let mut in_stream = request.into_inner();
        let (tx, rx) = mpsc::channel(16);

        tokio::spawn(async move {
            while let Some(item) = in_stream.next().await {
                match item {
                    Ok(cmd) => {
                        println!("[gRPC SERVER | BidiStream] Lenh: {} ({})", cmd.cmd, cmd.arg);
                        let (ok, detail) = match cmd.cmd.as_str() {
                            "SET_FAN" => (true, format!("Da dat toc do quat = {}%", cmd.arg)),
                            "REBOOT" => (true, format!("Da len lich reboot node '{}'", cmd.arg)),
                            _ => (false, format!("Lenh '{}' khong duoc ho tro", cmd.cmd)),
                        };
                        let ack = ControlAck {
                            cmd: cmd.cmd,
                            ok,
                            detail,
                        };
                        if tx.send(Ok(ack)).await.is_err() {
                            break;
                        }
                    }
                    Err(e) => {
                        eprintln!("[gRPC SERVER | BidiStream ERR] {e}");
                        break;
                    }
                }
            }
            println!("[gRPC SERVER | BidiStream] Dong phien dieu khien.");
        });

        Ok(Response::new(ReceiverStream::new(rx)))
    }
}

async fn run_server(addr: SocketAddr) -> Result<(), Box<dyn Error>> {
    let service = MyTelemetryService::default();
    // [M] Bọc TelemetryServiceServer bằng hàm check_auth để bắt buộc xác thực trên mọi RPC
    let protected_service = TelemetryServiceServer::with_interceptor(service, check_auth); // [M]
    println!("[gRPC SERVER] Dang lang nghe HTTP/2 tai http://{addr} (Auth Interceptor: ON)"); // [M]

    Server::builder()
        .add_service(protected_service) // [M] Đăng ký service đã được bảo vệ
        .serve(addr)
        .await?;
    Ok(())
}

// [M] Thêm tham số token: Option<&str> để test cả Client hợp lệ lẫn Client sai/thiếu token
async fn run_client(endpoint: &str, token: Option<&str>) -> Result<(), Box<dyn Error>> { // [M]
    println!("[gRPC CLIENT] Dang ket noi toi {endpoint} (token={:?})...", token); // [M]
    let channel = Channel::from_shared(endpoint.to_string())?.connect().await?; // [M] Tạo HTTP/2 Channel dùng chung

    // [M] Chuẩn bị giá trị MetadataValue nếu có truyền token
    let auth_header: Option<MetadataValue<_>> = match token { // [M]
        Some(t) => Some(t.parse()?), // [M] Parse chuỗi token thành ASCII MetadataValue
        None => None, // [M]
    }; // [M]

    // [M] Client Interceptor: tự động tiêm header "authorization" vào mọi request gửi đi
    let mut client = TelemetryServiceClient::with_interceptor(channel, move |mut req: Request<()>| { // [M]
        if let Some(ref val) = auth_header { // [M]
            req.metadata_mut().insert("authorization", val.clone()); // [M] Gắn token vào HTTP/2 Metadata
        } // [M]
        Ok(req) // [M]
    }); // [M]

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
    println!("[CLIENT -> ServerStream] Yeu cau 3 diem metric...");
    let mut stream = client
        .stream_metrics(Request::new(MetricsRequest {
            node_id: "orange-pi-01".to_string(),
            count: 3,
        }))
        .await?
        .into_inner();

    while let Some(point) = stream.message().await? {
        println!(
            "[CLIENT <- ServerStream] #{} | CPU: {:.1}% | Temp: {:.1}°C",
            point.seq, point.cpu_percent, point.temp_c
        );
    }

    // --- Test 3: Client Streaming RPC ---
    println!("\n[CLIENT -> ClientStream] Day 4 diem telemetry len Server...");
    let points = vec![
        MetricPoint { seq: 1, cpu_percent: 30.0, temp_c: 45.2 },
        MetricPoint { seq: 2, cpu_percent: 55.5, temp_c: 51.8 },
        MetricPoint { seq: 3, cpu_percent: 42.0, temp_c: 49.0 },
        MetricPoint { seq: 4, cpu_percent: 68.5, temp_c: 56.4 },
    ];
    let upload_resp = client
        .upload_telemetry(Request::new(tokio_stream::iter(points)))
        .await?
        .into_inner();
    println!(
        "[CLIENT <- ClientStream] Tong ket: {} diem | Avg CPU: {:.1}% | Max Temp: {:.1}°C\n",
        upload_resp.total_points, upload_resp.avg_cpu, upload_resp.max_temp
    );

    // --- Test 4: Bidirectional Streaming RPC ---
    println!("[CLIENT <-> BidiStream] Mo phien dieu khien 2 chieu...");
    let (cmd_tx, cmd_rx) = mpsc::channel(8);

    tokio::spawn(async move {
        let cmds = vec![
            ("SET_FAN", "80"),
            ("UNKNOWN_CMD", "xyz"),
            ("REBOOT", "orange-pi-01"),
        ];
        for (cmd, arg) in cmds {
            let _ = cmd_tx
                .send(ControlCommand {
                    cmd: cmd.to_string(),
                    arg: arg.to_string(),
                })
                .await;
            sleep(Duration::from_millis(300)).await;
        }
    });

    let mut ack_stream = client
        .live_control(Request::new(ReceiverStream::new(cmd_rx)))
        .await?
        .into_inner();

    while let Some(ack) = ack_stream.message().await? {
        println!(
            "[CLIENT <- BidiStream] cmd={} | ok={} | detail='{}'",
            ack.cmd, ack.ok, ack.detail
        );
    }

    println!("\n[DONE] Hoan tat du 4 kieu gRPC kem xac thuc Auth Interceptor!");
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
            run_client(&endpoint, Some(VALID_TOKEN)).await?; // [M] Gửi kèm token hợp lệ
        }
        "rogue" => { // [M] Chế độ test Client giả mạo gửi sai token -> phải bị chặn với mã Unauthenticated
            let endpoint = format!("http://{addr_str}");
            run_client(&endpoint, Some("Bearer sai-token-roi")).await?; // [M]
        }
        _ => {
            println!("Cach dung:");
            println!("  1) Server          : cargo run -- server [127.0.0.1:19051]");
            println!("  2) Client hop le   : cargo run -- client [127.0.0.1:19051]");
            println!("  3) Client sai auth : cargo run -- rogue [127.0.0.1:19051]"); // [M]
        }
    }

    Ok(())
}

// 2. Chạy và kiểm tra Interceptor
// Terminal 1 (gRPC Server có Auth Interceptor):
// cargo run -- server
// Terminal 2 (Test Client hợp lệ và Client sai token):
// # 1. Hợp lệ -> chạy trơn tru đủ 4 kiểu RPC
// cargo run -- client

// # 2. Sai token -> bị chặn ngay lập tức với Status { code: Unauthenticated, message: "Token khong hop le" }
// cargo run -- rogue

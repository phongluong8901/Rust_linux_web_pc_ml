// Sang Bước 2 của grpc-stream-service: bổ sung nốt 2 kiểu gRPC còn lại để hoàn thiện đủ bộ 4 kiểu giao tiếp trên HTTP/2:
// Client Streaming RPC (UploadTelemetry): Client gửi liên tục 1 luồng MetricPoint, Server gom lại tính trung bình CPU / nhiệt độ cao nhất rồi trả về 1 bản tổng kết UploadSummary.
// Bidirectional Streaming RPC (LiveControl): 2 chiều song công độc lập — Client gửi từng lệnh ControlCommand, Server xử lý và phản hồi ControlAck tức thì trên cùng 1 phiên.

use std::env;
use std::error::Error;
use std::net::SocketAddr;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::time::sleep;
use tokio_stream::wrappers::ReceiverStream;
use tokio_stream::StreamExt; // [M] Dùng .next() để đọc từng message từ luồng tonic::Streaming
use tonic::{transport::Server, Request, Response, Status, Streaming}; // [M] Thêm Streaming cho Client & Bidi Streaming

pub mod pb {
    tonic::include_proto!("telemetry");
}

use pb::telemetry_service_client::TelemetryServiceClient;
use pb::telemetry_service_server::{TelemetryService, TelemetryServiceServer};
use pb::{
    ControlAck, ControlCommand, MetricPoint, MetricsRequest, StatusReply, StatusRequest,
    UploadSummary, // [M] Import thêm 3 message mới tự sinh từ .proto
};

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

    // 3. [M] Client Streaming RPC: đọc toàn bộ luồng MetricPoint từ Client rồi trả về 1 UploadSummary
    async fn upload_telemetry(
        &self,
        request: Request<Streaming<MetricPoint>>,
    ) -> Result<Response<UploadSummary>, Status> {
        let mut in_stream = request.into_inner(); // [M] Lấy luồng dữ liệu Client đẩy lên
        let mut total_points = 0_u32; // [M] Đếm tổng số gói nhận được
        let mut sum_cpu = 0.0_f32; // [M] Cộng dồn CPU để tính trung bình
        let mut max_temp = f32::MIN; // [M] Theo dõi nhiệt độ cao nhất

        while let Some(item) = in_stream.next().await { // [M] Đọc từng gói cho tới khi Client đóng chiều gửi
            let point = item?; // [M] Trả lỗi Status nếu đường truyền đứt giữa chừng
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

        let avg_cpu = if total_points > 0 { sum_cpu / total_points as f32 } else { 0.0 }; // [M]
        let max_temp = if total_points > 0 { max_temp } else { 0.0 }; // [M]

        Ok(Response::new(UploadSummary {
            total_points,
            avg_cpu,
            max_temp,
        }))
    }

    // 4. [M] Bidirectional Streaming RPC: đọc lệnh và đẩy phản hồi song song trên cùng 1 phiên
    type LiveControlStream = ReceiverStream<Result<ControlAck, Status>>; // [M]

    async fn live_control(
        &self,
        request: Request<Streaming<ControlCommand>>,
    ) -> Result<Response<Self::LiveControlStream>, Status> {
        let mut in_stream = request.into_inner(); // [M] Luồng lệnh đi từ Client -> Server
        let (tx, rx) = mpsc::channel(16); // [M] Kênh đẩy ControlAck từ Server -> Client

        tokio::spawn(async move { // [M] Xử lý song công độc lập
            while let Some(item) = in_stream.next().await { // [M] Chờ từng lệnh mới
                match item {
                    Ok(cmd) => {
                        println!("[gRPC SERVER | BidiStream] Lenh: {} ({})", cmd.cmd, cmd.arg);
                        let (ok, detail) = match cmd.cmd.as_str() { // [M] Giả lập thực thi lệnh
                            "SET_FAN" => (true, format!("Da dat toc do quat = {}%", cmd.arg)),
                            "REBOOT" => (true, format!("Da len lich reboot node '{}'", cmd.arg)),
                            _ => (false, format!("Lenh '{}' khong duoc ho tro", cmd.cmd)),
                        };
                        let ack = ControlAck {
                            cmd: cmd.cmd,
                            ok,
                            detail,
                        };
                        if tx.send(Ok(ack)).await.is_err() { // [M] Gửi ACK ngay lập tức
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

        Ok(Response::new(ReceiverStream::new(rx))) // [M]
    }
}

async fn run_server(addr: SocketAddr) -> Result<(), Box<dyn Error>> {
    let service = MyTelemetryService::default();
    println!("[gRPC SERVER] Dang lang nghe HTTP/2 tai http://{addr}");

    Server::builder()
        .add_service(TelemetryServiceServer::new(service))
        .serve(addr)
        .await?;
    Ok(())
}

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

    // --- Test 3: [M] Client Streaming RPC ---
    println!("\n[CLIENT -> ClientStream] Day 4 diem telemetry len Server...");
    let points = vec![ // [M] Chuẩn bị 4 điểm dữ liệu cảm biến để stream lên
        MetricPoint { seq: 1, cpu_percent: 30.0, temp_c: 45.2 },
        MetricPoint { seq: 2, cpu_percent: 55.5, temp_c: 51.8 },
        MetricPoint { seq: 3, cpu_percent: 42.0, temp_c: 49.0 },
        MetricPoint { seq: 4, cpu_percent: 68.5, temp_c: 56.4 },
    ];
    let upload_resp = client
        .upload_telemetry(Request::new(tokio_stream::iter(points))) // [M] Chuyển Vec thành Stream gửi lên Server
        .await?
        .into_inner();
    println!(
        "[CLIENT <- ClientStream] Tong ket: {} diem | Avg CPU: {:.1}% | Max Temp: {:.1}°C\n",
        upload_resp.total_points, upload_resp.avg_cpu, upload_resp.max_temp
    );

    // --- Test 4: [M] Bidirectional Streaming RPC ---
    println!("[CLIENT <-> BidiStream] Mo phien dieu khien 2 chieu...");
    let (cmd_tx, cmd_rx) = mpsc::channel(8); // [M] Kênh gửi lệnh từ Client lên Server

    // [M] Đẩy lần lượt 3 lệnh cách nhau 300ms trên 1 task nền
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
        // Kết thúc block -> drop(cmd_tx) báo Server đóng chiều gửi
    });

    let mut ack_stream = client
        .live_control(Request::new(ReceiverStream::new(cmd_rx))) // [M] Mở luồng song công 2 chiều
        .await?
        .into_inner();

    while let Some(ack) = ack_stream.message().await? { // [M] Nhận từng ACK từ Server ngay khi lệnh được xử lý
        println!(
            "[CLIENT <- BidiStream] cmd={} | ok={} | detail='{}'",
            ack.cmd, ack.ok, ack.detail
        );
    }

    println!("\n[DONE] Hoan tat du 4 kieu gRPC (Unary, Server, Client, Bidi)!");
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


// 3. Chạy và kiểm tra
// Terminal 1 (gRPC Server):
// cargo run -- server
// Terminal 2 (gRPC Client — chạy đủ 4 kiểu RPC):
// cargo run -- client
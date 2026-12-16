use rkyv::{AlignedVec, Archive, Deserialize, Serialize}; // Bộ đệm căn chỉnh 16-byte và các macro cốt lõi của rkyv
use std::env; // Đọc tham số dòng lệnh (server / client)
use std::error::Error; // Kiểu lỗi tổng quát Box<dyn Error>
use std::net::SocketAddr; // Địa chỉ IP:Port lắng nghe TCP
use tokio::io::{AsyncReadExt, AsyncWriteExt}; // Đọc/ghi khung nhị phân [Length][Payload] trên TcpStream
use tokio::net::{TcpListener, TcpStream}; // Socket TCP bất đồng bộ

// Các lệnh RPC hỗ trợ; #[archive(check_bytes)] sinh code kiểm tra an toàn bộ nhớ khi nhận từ mạng
#[derive(Archive, Deserialize, Serialize, Debug)]
#[archive(check_bytes)]
enum RpcCommand {
    Ping,
    Echo { text: String },
    SumReadings { sensor_id: String, values: Vec<f32> },
}

// Gói tin RPC Request tuần tự hóa trực tiếp sang định dạng nhị phân của rkyv
#[derive(Archive, Deserialize, Serialize, Debug)]
#[archive(check_bytes)]
struct RpcRequest {
    request_id: u64,
    command: RpcCommand,
}

// Gói tin RPC Response trả về cho Client
#[derive(Archive, Deserialize, Serialize, Debug)]
#[archive(check_bytes)]
struct RpcResponse {
    request_id: u64,
    ok: bool,
    result_text: String,
    numeric_value: f64,
}

// Đóng khung và gửi 1 gói dữ liệu rkyv qua TCP: [4 byte độ dài Big-Endian][Payload byte]
async fn send_rkyv_frame<T>(stream: &mut TcpStream, msg: &T) -> Result<(), Box<dyn Error + Send + Sync>>
where
    T: Serialize<rkyv::ser::serializers::AllocSerializer<256>>,
{
    // Tuần tự hóa struct thành AlignedVec (các con trỏ bên trong được lưu dạng offset tương đối)
    let bytes = rkyv::to_bytes::<_, 256>(msg)
        .map_err(|e| format!("Loi serialize rkyv: {e}"))?;

    let len = bytes.len() as u32;
    stream.write_all(&len.to_be_bytes()).await?; // Gửi 4 byte header kích thước khung
    stream.write_all(&bytes).await?;             // Gửi toàn bộ payload nhị phân
    stream.flush().await?;
    Ok(())
}

// Đọc 1 khung nhị phân từ TCP vào AlignedVec (đảm bảo căn chỉnh bộ nhớ cho Zero-Copy)
async fn recv_aligned_frame(stream: &mut TcpStream) -> Result<Option<AlignedVec>, Box<dyn Error + Send + Sync>> {
    let mut len_buf = [0u8; 4];
    match stream.read_exact(&mut len_buf).await {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None), // Client đóng kết nối gọn gàng
        Err(e) => return Err(Box::new(e)),
    }

    let len = u32::from_be_bytes(len_buf) as usize;
    if len > 16 * 1024 * 1024 {
        return Err("Khung du lieu vuot qua gioi han 16MB".into());
    }

    let mut raw = vec![0u8; len];
    stream.read_exact(&mut raw).await?;

    // Đưa vào AlignedVec (căn chỉnh 16-byte) để check_archived_root ép kiểu tham chiếu an toàn
    let mut aligned = AlignedVec::with_capacity(len);
    aligned.extend_from_slice(&raw);
    Ok(Some(aligned))
}

// Xử lý 1 kết nối Client: đọc trực tiếp ArchivedRpcRequest trên buffer mà KHÔNG Deserialize
async fn handle_client(mut stream: TcpStream) -> Result<(), Box<dyn Error + Send + Sync>> {
    let peer = stream.peer_addr()?;
    println!("[ZERO-COPY SERVER] Client ket noi: {peer}");

    while let Some(buf) = recv_aligned_frame(&mut stream).await? {
        // BƯỚC QUAN TRỌNG NHẤT CỦA ZERO-COPY:
        // Chỉ kiểm tra tính hợp lệ của offset/alignment trên buffer và ép kiểu tham chiếu &ArchivedRpcRequest.
        // Hoàn toàn KHÔNG cấp phát String/Vec mới trên Heap!
        let archived_req = rkyv::check_archived_root::<RpcRequest>(&buf)
            .map_err(|e| format!("Goi tin rkyv khong hop le: {e}"))?;

        let buf_start = buf.as_ptr() as usize;
        let buf_end = buf_start + buf.len();

        let resp = match &archived_req.command {
            ArchivedRpcCommand::Ping => {
                println!(
                    "[SERVER <- #{0}] Ping (Zero-copy tu buffer 0x{buf_start:x}..0x{buf_end:x})",
                    archived_req.request_id
                );
                RpcResponse {
                    request_id: archived_req.request_id,
                    ok: true,
                    result_text: "pong-zero-copy".to_string(),
                    numeric_value: 0.0,
                }
            }
            ArchivedRpcCommand::Echo { text } => {
                // text.as_str() trỏ thẳng vào vùng nhớ bên trong `buf`
                let str_ptr = text.as_str().as_ptr() as usize;
                println!(
                    "[SERVER <- #{0}] Echo '{1}' | Con tro &str=0x{str_ptr:x} (nam tron trong buffer 0x{buf_start:x}..0x{buf_end:x})",
                    archived_req.request_id,
                    text.as_str()
                );
                RpcResponse {
                    request_id: archived_req.request_id,
                    ok: true,
                    result_text: text.as_str().to_string(),
                    numeric_value: text.len() as f64,
                }
            }
            ArchivedRpcCommand::SumReadings { sensor_id, values } => {
                // values là ArchivedVec<f32>, duyệt trực tiếp trên slice nằm trong buffer mạng
                let slice_ptr = values.as_ptr() as usize;
                let sum: f32 = values.iter().sum();
                let avg = if values.is_empty() { 0.0 } else { sum / values.len() as f32 };
                println!(
                    "[SERVER <- #{0}] SumReadings sensor='{1}' ({2} mau) | Con tro &[f32]=0x{slice_ptr:x} (nam trong buffer 0x{buf_start:x}..0x{buf_end:x})",
                    archived_req.request_id,
                    sensor_id.as_str(),
                    values.len()
                );
                RpcResponse {
                    request_id: archived_req.request_id,
                    ok: true,
                    result_text: format!("sensor={} avg={avg:.2}", sensor_id.as_str()),
                    numeric_value: sum as f64,
                }
            }
        };

        send_rkyv_frame(&mut stream, &resp).await?;
    }

    println!("[ZERO-COPY SERVER] Client ngat ket noi: {peer}");
    Ok(())
}

// Chạy Zero-Copy RPC Server
async fn run_server(addr: SocketAddr) -> Result<(), Box<dyn Error>> {
    let listener = TcpListener::bind(addr).await?;
    println!("[ZERO-COPY SERVER] Dang lang nghe TCP tai {addr}");

    loop {
        let (stream, _) = listener.accept().await?;
        tokio::spawn(async move {
            if let Err(e) = handle_client(stream).await {
                eprintln!("[SERVER ERR] {e}");
            }
        });
    }
}

// Chạy Zero-Copy RPC Client gửi 3 loại lệnh và đọc phản hồi cũng bằng Zero-Copy
async fn run_client(addr: SocketAddr) -> Result<(), Box<dyn Error>> {
    println!("[ZERO-COPY CLIENT] Dang ket noi toi {addr}...");
    let mut stream = TcpStream::connect(addr).await?;

    let requests = vec![
        RpcRequest {
            request_id: 1,
            command: RpcCommand::Ping,
        },
        RpcRequest {
            request_id: 2,
            command: RpcCommand::Echo {
                text: "Du lieu doc truc tiep tu buffer khong copy!".to_string(),
            },
        },
        RpcRequest {
            request_id: 3,
            command: RpcCommand::SumReadings {
                sensor_id: "imu-stm32h7".to_string(),
                values: vec![10.5, 20.0, 30.25, 39.25],
            },
        },
    ];

    for req in &requests {
        send_rkyv_frame(&mut stream, req).await?;

        // Nhận phản hồi và truy cập trực tiếp ArchivedRpcResponse không cần giải mã
        let resp_buf = recv_aligned_frame(&mut stream)
            .await
            .map_err(|e| e as Box<dyn Error>)?
            .ok_or("Server dong ket noi bat ngo")?;

        let archived_resp = rkyv::check_archived_root::<RpcResponse>(&resp_buf)
            .map_err(|e| format!("Loi validate response: {e}"))?;

        println!(
            "[CLIENT <- #{}] ok={} | numeric={:.2} | text='{}'",
            archived_resp.request_id,
            archived_resp.ok,
            archived_resp.numeric_value,
            archived_resp.result_text.as_str()
        );
    }

    println!("\n[DONE] Hoan tat 3 lenh Zero-Copy RPC!");
    Ok(())
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let mode = env::args().nth(1).unwrap_or_else(|| "server".to_string());
    let addr: SocketAddr = env::args()
        .nth(2)
        .unwrap_or_else(|| "127.0.0.1:19061".to_string())
        .parse()?;

    match mode.as_str() {
        "server" => run_server(addr).await?,
        "client" => run_client(addr).await?,
        _ => {
            println!("Cach dung:");
            println!("  Server: cargo run -- server [127.0.0.1:19061]");
            println!("  Client: cargo run -- client [127.0.0.1:19061]");
        }
    }

    Ok(())
}

// 4. Chạy và kiểm tra trên 2 cửa sổ PowerShell
// Terminal 1 (Zero-Copy RPC Server):
// cargo run -- server
// Terminal 2 (Zero-Copy RPC Client):
// cargo run -- client
// Quan sát log trên Terminal 1: địa chỉ con trỏ &str và &[f32] đều nằm gọn bên trong dải địa chỉ 0x... của buf nhận từ mạng — chứng minh dữ liệu được đọc trực tiếp mà không qua bước giải mã hay cấp phát lại bộ nhớ.


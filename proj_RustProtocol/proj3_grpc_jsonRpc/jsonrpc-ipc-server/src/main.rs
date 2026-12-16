// Sang Bước 3 (bước cuối của jsonrpc-ipc-server): bổ sung tầng truyền tải IPC cục bộ bằng Windows Named Pipe (\\.\pipe\jsonrpc-lab) (tự động dùng Unix Domain Socket khi biên dịch trên Linux) kèm chế độ IPC Client CLI để test giao tiếp giữa 2 tiến trình độc lập không đi qua TCP/IP.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::env;
use std::error::Error;
use tokio::io::{self, AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader}; // [M] Thêm AsyncRead/AsyncWrite cho hàm xử lý IPC dùng chung

#[cfg(windows)] // [M] Chỉ nạp Named Pipe khi biên dịch trên Windows
use tokio::net::windows::named_pipe::{ClientOptions, ServerOptions}; // [M]

#[cfg(unix)] // [M] Tự động chuyển sang Unix Domain Socket khi biên dịch trên Linux/macOS
use tokio::net::{UnixListener, UnixStream}; // [M]

#[cfg(windows)]
const DEFAULT_IPC_PATH: &str = r"\\.\pipe\jsonrpc-lab"; // [M] Đường dẫn chuẩn của Windows Named Pipe
#[cfg(unix)]
const DEFAULT_IPC_PATH: &str = "/tmp/jsonrpc-lab.sock"; // [M] Đường dẫn chuẩn của Unix Domain Socket

#[derive(Debug, Deserialize)]
struct JsonRpcRequest {
    jsonrpc: String,
    method: String,
    #[serde(default)]
    params: Value,
    id: Option<Value>,
}

#[derive(Debug, Serialize)]
struct JsonRpcError {
    code: i32,
    message: String,
}

#[derive(Debug, Serialize)]
struct JsonRpcResponse {
    jsonrpc: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<JsonRpcError>,
    id: Value,
}

impl JsonRpcResponse {
    fn ok(id: Value, result: Value) -> Self {
        Self {
            jsonrpc: "2.0",
            result: Some(result),
            error: None,
            id,
        }
    }

    fn err(id: Value, code: i32, message: impl Into<String>) -> Self {
        Self {
            jsonrpc: "2.0",
            result: None,
            error: Some(JsonRpcError {
                code,
                message: message.into(),
            }),
            id,
        }
    }
}

fn dispatch(req: JsonRpcRequest) -> Option<JsonRpcResponse> {
    let Some(id) = req.id else {
        eprintln!("[NOTIFY] Nhan notification '{}' params={}", req.method, req.params);
        return None;
    };

    if req.jsonrpc != "2.0" {
        return Some(JsonRpcResponse::err(id, -32600, "Invalid Request: jsonrpc phai la '2.0'"));
    }

    let resp = match req.method.as_str() {
        "sys.ping" => JsonRpcResponse::ok(id, json!({ "pong": true })),
        "sys.echo" => JsonRpcResponse::ok(id, req.params),
        "math.add" => {
            let pair = if let Some(arr) = req.params.as_array() {
                arr.get(0).and_then(Value::as_f64).zip(arr.get(1).and_then(Value::as_f64))
            } else {
                req.params.get("a").and_then(Value::as_f64)
                    .zip(req.params.get("b").and_then(Value::as_f64))
            };

            match pair {
                Some((a, b)) => JsonRpcResponse::ok(id, json!(a + b)),
                None => JsonRpcResponse::err(id, -32602, "Invalid params: can {a, b} hoac [a, b] dang so"),
            }
        }
        "rpc.listMethods" => {
            JsonRpcResponse::ok(id, json!(["sys.ping", "sys.echo", "math.add", "rpc.listMethods"]))
        }
        _ => JsonRpcResponse::err(id, -32601, format!("Method not found: '{}'", req.method)),
    };

    Some(resp)
}

fn handle_single_value(val: Value) -> Option<JsonRpcResponse> {
    match serde_json::from_value::<JsonRpcRequest>(val) {
        Ok(req) => dispatch(req),
        Err(_) => Some(JsonRpcResponse::err(
            Value::Null,
            -32600,
            "Invalid Request: cau truc khong dung chuan JSON-RPC 2.0",
        )),
    }
}

fn handle_raw_payload(payload: &str) -> Option<String> {
    let trimmed = payload.trim();
    if trimmed.is_empty() {
        return None;
    }

    let parsed: Value = match serde_json::from_str(trimmed) {
        Ok(v) => v,
        Err(e) => {
            let err_resp = JsonRpcResponse::err(Value::Null, -32700, format!("Parse error: {e}"));
            return Some(serde_json::to_string(&err_resp).unwrap());
        }
    };

    match parsed {
        Value::Array(items) => {
            if items.is_empty() {
                let err_resp = JsonRpcResponse::err(Value::Null, -32600, "Invalid Request: batch rong");
                return Some(serde_json::to_string(&err_resp).unwrap());
            }

            let mut responses = Vec::new();
            for item in items {
                if let Some(resp) = handle_single_value(item) {
                    responses.push(resp);
                }
            }

            if responses.is_empty() {
                None
            } else {
                Some(serde_json::to_string(&responses).unwrap())
            }
        }
        other => handle_single_value(other).map(|r| serde_json::to_string(&r).unwrap()),
    }
}

async fn run_stdio_ndjson() -> Result<(), Box<dyn Error>> {
    eprintln!("[JSON-RPC 2.0 | STDIO-NDJSON] San sang nhan lenh (ho tro Single + Batch)...");
    let mut reader = BufReader::new(io::stdin()).lines();
    let mut stdout = io::stdout();

    while let Some(line) = reader.next_line().await? {
        if let Some(reply_json) = handle_raw_payload(&line) {
            stdout.write_all(reply_json.as_bytes()).await?;
            stdout.write_all(b"\n").await?;
            stdout.flush().await?;
        }
    }
    Ok(())
}

async fn run_stdio_lsp() -> Result<(), Box<dyn Error>> {
    eprintln!("[JSON-RPC 2.0 | STDIO-LSP] San sang nhan khung Content-Length...");
    let mut reader = BufReader::new(io::stdin());
    let mut stdout = io::stdout();

    loop {
        let mut content_length: Option<usize> = None;
        let mut line = String::new();

        loop {
            line.clear();
            let n = reader.read_line(&mut line).await?;
            if n == 0 {
                return Ok(());
            }
            let trimmed = line.trim();
            if trimmed.is_empty() {
                break;
            }
            if let Some((k, v)) = trimmed.split_once(':') {
                if k.trim().eq_ignore_ascii_case("content-length") {
                    content_length = v.trim().parse::<usize>().ok();
                }
            }
        }

        let Some(len) = content_length else {
            eprintln!("[LSP ERR] Thieu header Content-Length hop le");
            continue;
        };

        let mut body = vec![0u8; len];
        reader.read_exact(&mut body).await?;
        let payload = String::from_utf8_lossy(&body);

        if let Some(reply_json) = handle_raw_payload(&payload) {
            let framed = format!("Content-Length: {}\r\n\r\n{}", reply_json.len(), reply_json);
            stdout.write_all(framed.as_bytes()).await?;
            stdout.flush().await?;
        }
    }
}

// [M] Hàm xử lý chung cho 1 kết nối IPC (dùng được cho cả Windows Named Pipe lẫn Linux Unix Socket)
async fn handle_ipc_stream<S>(stream: S, client_id: u32) // [M]
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let mut reader = BufReader::new(stream); // [M] Bọc BufReader để đọc từng dòng NDJSON
    let mut line = String::new();
    eprintln!("[IPC SERVER] Client #{client_id} da ket noi.");

    loop {
        line.clear();
        match reader.read_line(&mut line).await {
            Ok(0) => break, // [M] Client đóng kết nối IPC
            Ok(_) => {
                eprintln!("[IPC SERVER <- #{client_id}] {}", line.trim());
                if let Some(reply_json) = handle_raw_payload(&line) {
                    let writer = reader.get_mut(); // [M] Lấy lại quyền ghi trực tiếp xuống pipe/socket
                    if writer.write_all(reply_json.as_bytes()).await.is_err()
                        || writer.write_all(b"\n").await.is_err()
                        || writer.flush().await.is_err()
                    {
                        break;
                    }
                }
            }
            Err(e) => {
                eprintln!("[IPC SERVER ERR #{client_id}] {e}");
                break;
            }
        }
    }
    eprintln!("[IPC SERVER] Client #{client_id} da ngat ket noi.");
}

// [M] Khởi chạy IPC Server trên Windows Named Pipe
#[cfg(windows)]
async fn run_ipc_server(pipe_name: &str) -> Result<(), Box<dyn Error>> { // [M]
    let mut server = ServerOptions::new()
        .first_pipe_instance(true) // [M] Đảm bảo đây là instance đầu tiên sở hữu tên pipe này
        .create(pipe_name)?;
    eprintln!("[JSON-RPC 2.0 | NAMED PIPE] Dang lang nghe tai {pipe_name}");

    let mut client_id = 0_u32;
    loop {
        server.connect().await?; // [M] Chờ 1 tiến trình Client kết nối vào Named Pipe
        client_id += 1;
        let connected = server; // [M] Chuyển quyền sở hữu pipe đã kết nối sang task xử lý
        server = ServerOptions::new().create(pipe_name)?; // [M] Tạo ngay instance mới để đón Client tiếp theo

        tokio::spawn(async move {
            handle_ipc_stream(connected, client_id).await;
        });
    }
}

// [M] Khởi chạy IPC Server trên Linux/macOS Unix Domain Socket
#[cfg(unix)]
async fn run_ipc_server(sock_path: &str) -> Result<(), Box<dyn Error>> { // [M]
    let _ = std::fs::remove_file(sock_path); // [M] Xóa file socket cũ nếu tồn tại
    let listener = UnixListener::bind(sock_path)?;
    eprintln!("[JSON-RPC 2.0 | UNIX SOCKET] Dang lang nghe tai {sock_path}");

    let mut client_id = 0_u32;
    loop {
        let (stream, _) = listener.accept().await?;
        client_id += 1;
        tokio::spawn(async move {
            handle_ipc_stream(stream, client_id).await;
        });
    }
}

// [M] Chạy IPC Client CLI gửi thử Single Request, Notification và Batch Request qua Named Pipe / Unix Socket
async fn run_ipc_client(ipc_path: &str) -> Result<(), Box<dyn Error>> { // [M]
    println!("[IPC CLIENT] Dang ket noi toi {ipc_path}...");

    #[cfg(windows)]
    let stream = ClientOptions::new().open(ipc_path)?; // [M] Mở kết nối tới Windows Named Pipe
    #[cfg(unix)]
    let stream = UnixStream::connect(ipc_path).await?; // [M] Mở kết nối tới Unix Domain Socket

    let mut reader = BufReader::new(stream);
    let test_cases = vec![
        (true,  r#"{"jsonrpc":"2.0","method":"sys.ping","id":1}"#),
        (false, r#"{"jsonrpc":"2.0","method":"audit.log","params":{"event":"ipc_connected"}}"#), // Notification -> không chờ trả lời
        (true,  r#"[{"jsonrpc":"2.0","method":"math.add","params":[12,30],"id":2},{"jsonrpc":"2.0","method":"rpc.listMethods","id":3}]"#),
    ];

    for (expect_reply, payload) in test_cases {
        println!("[IPC CLIENT ->] {payload}");
        let writer = reader.get_mut();
        writer.write_all(payload.as_bytes()).await?;
        writer.write_all(b"\n").await?;
        writer.flush().await?;

        if expect_reply {
            let mut reply = String::new();
            reader.read_line(&mut reply).await?;
            println!("[IPC CLIENT <-] {}\n", reply.trim());
        } else {
            println!("[IPC CLIENT <-] (Notification: khong cho Response)\n");
        }
    }

    Ok(())
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let mode = env::args().nth(1).unwrap_or_else(|| "stdio".to_string());
    let ipc_path = env::args()
        .nth(2)
        .unwrap_or_else(|| DEFAULT_IPC_PATH.to_string()); // [M] Cho phép đổi tên pipe/socket qua tham số 2

    match mode.as_str() {
        "stdio" => run_stdio_ndjson().await?,
        "lsp" => run_stdio_lsp().await?,
        "ipc-server" => run_ipc_server(&ipc_path).await?, // [M] Chạy Server qua Named Pipe / Unix Socket
        "ipc-client" => run_ipc_client(&ipc_path).await?, // [M] Chạy Client test giao tiếp IPC
        _ => {
            eprintln!("Cach dung:");
            eprintln!("  1) NDJSON (MCP) : cargo run -- stdio");
            eprintln!("  2) LSP Framing  : cargo run -- lsp");
            eprintln!("  3) IPC Server   : cargo run -- ipc-server [{DEFAULT_IPC_PATH}]");
            eprintln!("  4) IPC Client   : cargo run -- ipc-client [{DEFAULT_IPC_PATH}]");
        }
    }

    Ok(())
}

// 2. Chạy và kiểm tra giao tiếp IPC trên 2 cửa sổ PowerShell
// Terminal 1 (IPC Server lắng nghe trên \\.\pipe\jsonrpc-lab):
// cargo run -- ipc-server
// Terminal 2 (IPC Client kết nối thẳng qua Named Pipe):
// cargo run -- ipc-client


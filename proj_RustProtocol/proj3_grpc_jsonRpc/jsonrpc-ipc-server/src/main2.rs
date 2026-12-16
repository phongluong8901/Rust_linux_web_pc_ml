// Sang Bước 2 của jsonrpc-ipc-server: bổ sung Batch Request (gửi mảng nhiều lệnh JSON-RPC cùng lúc theo đúng đặc tả 2.0) và chế độ Content-Length Framing (Content-Length: N\r\n\r\n{...} — chuẩn đóng khung của LSP).

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::env; // [M] Đọc tham số dòng lệnh để chọn chế độ "stdio" (NDJSON) hoặc "lsp" (Content-Length)
use std::error::Error;
use tokio::io::{self, AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader}; // [M] Thêm AsyncReadExt để đọc chính xác N byte body của chuẩn LSP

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

// [M] Xử lý 1 đối tượng JSON đơn lẻ (dùng chung cho cả Single Request và từng phần tử trong Batch)
fn handle_single_value(val: Value) -> Option<JsonRpcResponse> { // [M]
    match serde_json::from_value::<JsonRpcRequest>(val) { // [M]
        Ok(req) => dispatch(req), // [M]
        Err(_) => Some(JsonRpcResponse::err( // [M] JSON đúng cú pháp nhưng thiếu trường bắt buộc -> -32600
            Value::Null,
            -32600,
            "Invalid Request: cau truc khong dung chuan JSON-RPC 2.0",
        )),
    }
}

// [M] Nâng cấp hàm xử lý payload: hỗ trợ cả Single Request lẫn Batch Request (mảng JSON)
fn handle_raw_payload(payload: &str) -> Option<String> { // [M]
    let trimmed = payload.trim();
    if trimmed.is_empty() {
        return None;
    }

    // [M] Parse sang Value trước để phân biệt Object đơn lẻ hay Array (Batch)
    let parsed: Value = match serde_json::from_str(trimmed) { // [M]
        Ok(v) => v,
        Err(e) => {
            let err_resp = JsonRpcResponse::err(Value::Null, -32700, format!("Parse error: {e}"));
            return Some(serde_json::to_string(&err_resp).unwrap());
        }
    };

    match parsed { // [M]
        Value::Array(items) => { // [M] Trường hợp Batch Request: [...]
            if items.is_empty() { // [M] Theo đặc tả JSON-RPC 2.0, mảng rỗng [] là Invalid Request (-32600)
                let err_resp = JsonRpcResponse::err(Value::Null, -32600, "Invalid Request: batch rong");
                return Some(serde_json::to_string(&err_resp).unwrap());
            }

            let mut responses = Vec::new(); // [M] Gom toàn bộ phản hồi của các phần tử trong batch
            for item in items { // [M]
                if let Some(resp) = handle_single_value(item) { // [M] Bỏ qua các Notification trong batch
                    responses.push(resp); // [M]
                }
            }

            if responses.is_empty() { // [M] Nếu toàn bộ batch đều là Notification -> không trả về gì
                None // [M]
            } else {
                Some(serde_json::to_string(&responses).unwrap()) // [M] Trả về mảng JSON Response
            }
        }
        other => handle_single_value(other).map(|r| serde_json::to_string(&r).unwrap()), // [M] Single Request
    }
}

// [M] Chế độ 1: NDJSON qua stdio (mỗi dòng 1 JSON — chuẩn MCP)
async fn run_stdio_ndjson() -> Result<(), Box<dyn Error>> { // [M]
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

// [M] Chế độ 2: Content-Length Framing qua stdio (chuẩn LSP: "Content-Length: N\r\n\r\n{...}")
async fn run_stdio_lsp() -> Result<(), Box<dyn Error>> { // [M]
    eprintln!("[JSON-RPC 2.0 | STDIO-LSP] San sang nhan khung Content-Length...");
    let mut reader = BufReader::new(io::stdin());
    let mut stdout = io::stdout();

    loop { // [M] Vòng lặp đọc từng khung LSP
        let mut content_length: Option<usize> = None; // [M] Lưu độ dài body trích từ header
        let mut line = String::new(); // [M]

        // [M] Đọc các dòng Header cho tới dòng trống (\r\n)
        loop {
            line.clear();
            let n = reader.read_line(&mut line).await?;
            if n == 0 {
                return Ok(()); // [M] Đóng gọn gàng khi hết luồng stdin (EOF)
            }
            let trimmed = line.trim();
            if trimmed.is_empty() {
                break; // [M] Kết thúc phần Header, chuẩn bị đọc Body
            }
            if let Some((k, v)) = trimmed.split_once(':') {
                if k.trim().eq_ignore_ascii_case("content-length") {
                    content_length = v.trim().parse::<usize>().ok(); // [M] Parse số byte của Body
                }
            }
        }

        let Some(len) = content_length else { // [M] Bỏ qua khung thiếu header Content-Length hợp lệ
            eprintln!("[LSP ERR] Thieu header Content-Length hop le");
            continue;
        };

        let mut body = vec![0u8; len]; // [M] Cấp phát bộ đệm đúng bằng Content-Length byte
        reader.read_exact(&mut body).await?; // [M] Đọc đủ chính xác `len` byte JSON
        let payload = String::from_utf8_lossy(&body); // [M]

        if let Some(reply_json) = handle_raw_payload(&payload) { // [M] Xử lý JSON-RPC (Single hoặc Batch)
            // [M] Đóng khung phản hồi theo đúng chuẩn LSP: Content-Length: <bytes>\r\n\r\n<json>
            let framed = format!("Content-Length: {}\r\n\r\n{}", reply_json.len(), reply_json);
            stdout.write_all(framed.as_bytes()).await?;
            stdout.flush().await?;
        }
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let mode = env::args().nth(1).unwrap_or_else(|| "stdio".to_string()); // [M] Mặc định chạy NDJSON

    match mode.as_str() { // [M]
        "stdio" => run_stdio_ndjson().await?, // [M]
        "lsp" => run_stdio_lsp().await?, // [M]
        _ => {
            eprintln!("Cach dung:");
            eprintln!("  1) NDJSON (MCP): cargo run -- stdio");
            eprintln!("  2) LSP Framing : cargo run -- lsp");
        }
    }

    Ok(())
}

// 2. Chạy và kiểm tra cả Batch Request lẫn LSP Framing
// Test 1 — Batch Request (gửi mảng 3 lệnh gồm 2 Request + 1 Notification):
// @'
// [{"jsonrpc":"2.0","method":"sys.ping","id":1},{"jsonrpc":"2.0","method":"log.only"},{"jsonrpc":"2.0","method":"math.add","params":[7,8],"id":2}]
// []
// '@ | cargo run -- stdio
// (Dòng đầu trả về mảng 2 kết quả id: 1 và id: 2, bỏ qua log.only; dòng [] trả về lỗi -32600.)
// Test 2 — LSP Content-Length Framing:
// $body = '{"jsonrpc":"2.0","method":"math.add","params":{"a":40,"b":2},"id":99}'
// "Content-Length: $($body.Length)`r`n`r`n$body" | cargo run -- lsp
// (Server sẽ trả về đúng định dạng Content-Length: 41\r\n\r\n{"jsonrpc":"2.0","result":42.0,"id":99}.)

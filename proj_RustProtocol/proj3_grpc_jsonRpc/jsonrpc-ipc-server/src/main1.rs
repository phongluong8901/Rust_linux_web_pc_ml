use serde::{Deserialize, Serialize}; // Macro tự sinh code chuyển đổi struct <-> JSON
use serde_json::{json, Value}; // Kiểu Value linh hoạt cho params/result/id của JSON-RPC 2.0
use std::error::Error; // Kiểu lỗi tổng quát Box<dyn Error>
use tokio::io::{self, AsyncBufReadExt, AsyncWriteExt, BufReader}; // Đọc/ghi bất đồng bộ trên stdin và stdout

// Cấu trúc 1 gói tin JSON-RPC 2.0 Request (hoặc Notification nếu thiếu trường `id`)
#[derive(Debug, Deserialize)]
struct JsonRpcRequest {
    jsonrpc: String,           // Bắt buộc phải đúng chuỗi "2.0"
    method: String,            // Tên hàm từ xa cần gọi (vd: "math.add", "sys.echo")
    #[serde(default)]
    params: Value,             // Tham số truyền vào (có thể là Object, Array hoặc Null)
    id: Option<Value>,         // Có `id` -> Request (cần trả lời); `None` -> Notification (không trả lời)
}

// Cấu trúc đối tượng lỗi chuẩn theo đặc tả JSON-RPC 2.0
#[derive(Debug, Serialize)]
struct JsonRpcError {
    code: i32,                 // Mã lỗi chuẩn (-32700, -32600, -32601, -32602, -32603)
    message: String,           // Mô tả ngắn gọn nguyên nhân lỗi
}

// Cấu trúc gói tin JSON-RPC 2.0 Response
#[derive(Debug, Serialize)]
struct JsonRpcResponse {
    jsonrpc: &'static str,     // Luôn là "2.0"
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<Value>,     // Chỉ xuất hiện khi thực thi thành công
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<JsonRpcError>, // Chỉ xuất hiện khi xảy ra lỗi
    id: Value,                 // Khớp đúng `id` của Request (hoặc Null nếu lỗi Parse Error)
}

impl JsonRpcResponse {
    // Tạo phản hồi thành công
    fn ok(id: Value, result: Value) -> Self {
        Self {
            jsonrpc: "2.0",
            result: Some(result),
            error: None,
            id,
        }
    }

    // Tạo phản hồi lỗi kèm mã lỗi chuẩn JSON-RPC 2.0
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

// Bộ định tuyến và thực thi các method JSON-RPC 2.0
fn dispatch(req: JsonRpcRequest) -> Option<JsonRpcResponse> {
    // Nếu không có `id` -> đây là Notification (chỉ thực thi, tuyệt đối KHÔNG trả về Response)
    let Some(id) = req.id else {
        eprintln!("[NOTIFY] Nhan notification '{}' params={}", req.method, req.params);
        return None;
    };

    // Kiểm tra đúng phiên bản giao thức "2.0"
    if req.jsonrpc != "2.0" {
        return Some(JsonRpcResponse::err(id, -32600, "Invalid Request: jsonrpc phai la '2.0'"));
    }

    // Định tuyến theo tên method
    let resp = match req.method.as_str() {
        // 1. Kiểm tra kết nối
        "sys.ping" => JsonRpcResponse::ok(id, json!({ "pong": true })),

        // 2. Phản hồi lại nguyên văn dữ liệu
        "sys.echo" => JsonRpcResponse::ok(id, req.params),

        // 3. Cộng 2 số: nhận {"a": 10, "b": 25} hoặc [10, 25]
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

        // 4. Liệt kê các method hỗ trợ (giống tools/list trong MCP)
        "rpc.listMethods" => {
            JsonRpcResponse::ok(id, json!(["sys.ping", "sys.echo", "math.add", "rpc.listMethods"]))
        }

        // Không tìm thấy method -> mã lỗi chuẩn -32601 (Method not found)
        _ => JsonRpcResponse::err(id, -32601, format!("Method not found: '{}'", req.method)),
    };

    Some(resp)
}

// Xử lý 1 dòng JSON thô và trả về chuỗi JSON Response (nếu cần trả lời)
fn handle_raw_line(line: &str) -> Option<String> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return None; // Bỏ qua dòng trống
    }

    match serde_json::from_str::<JsonRpcRequest>(trimmed) {
        Ok(req) => dispatch(req).map(|r| serde_json::to_string(&r).unwrap()),
        Err(e) => {
            // Lỗi cú pháp JSON -> mã lỗi chuẩn -32700 (Parse error), id luôn là null
            let err_resp = JsonRpcResponse::err(Value::Null, -32700, format!("Parse error: {e}"));
            Some(serde_json::to_string(&err_resp).unwrap())
        }
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    // Lưu ý quan trọng của stdio IPC (LSP/MCP): mọi log debug PHẢI in ra stderr (eprintln!)
    // để giữ stdout hoàn toàn sạch cho các gói tin JSON-RPC.
    eprintln!("[JSON-RPC 2.0 | STDIO] San sang nhan lenh tren stdin (Ctrl+C de thoat)...");

    let stdin = io::stdin();
    let mut stdout = io::stdout();
    let mut reader = BufReader::new(stdin).lines(); // Đọc từng dòng NDJSON từ stdin

    while let Some(line) = reader.next_line().await? {
        if let Some(reply_json) = handle_raw_line(&line) {
            stdout.write_all(reply_json.as_bytes()).await?; // Ghi gói JSON Response ra stdout
            stdout.write_all(b"\n").await?;                 // Kết thúc bằng \n theo chuẩn NDJSON
            stdout.flush().await?;                          // Xả ngay để tiến trình gọi nhận tức thì
        }
    }

    Ok(())
}

// 4. Chạy và kiểm tra trên PowerShell
// Chạy chương trình rồi dán lần lượt từng dòng JSON dưới đây vào cửa sổ Terminal (nhấn Enter sau mỗi dòng):
// cargo run
// Các gói tin test (dán từng dòng):
// {"jsonrpc":"2.0","method":"sys.ping","id":1}
// {"jsonrpc":"2.0","method":"math.add","params":{"a":15,"b":27},"id":2}
// {"jsonrpc":"2.0","method":"math.add","params":[100,250],"id":3}
// {"jsonrpc":"2.0","method":"log.event","params":{"msg":"khong can tra loi"}}
// {"jsonrpc":"2.0","method":"khong.ton.tai","id":4}
// {json-loi-cu-phap
// Quan sát:
// id: 1, 2, 3 trả về result.
// log.event (không có id) chỉ ghi log ra stderr, không in Response ra stdout.
// khong.ton.tai trả mã lỗi -32601, còn {json-loi-cu-phap trả mã lỗi -32700 với "id": null.

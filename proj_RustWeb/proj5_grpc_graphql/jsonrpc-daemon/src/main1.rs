use axum::{routing::post, Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Deserialize)] // Khuôn gói tin chuẩn JSON-RPC 2.0 Client gửi lên
struct RpcRequest {
    jsonrpc: String, // Bắt buộc phải là "2.0"
    method: String,  // Tên hàm muốn gọi (vd: "ping", "math.add")
    #[serde(default)] // Cho phép bỏ qua trường params nếu hàm không cần tham số
    params: Value, // Tham số truyền vào (mảng hoặc object JSON)
    #[serde(default)]
    id: Value, // Mã định danh request để đối chiếu với response
}

#[derive(Serialize)] // Khuôn lỗi chuẩn JSON-RPC 2.0
struct RpcError {
    code: i32, // Mã lỗi chuẩn: -32600 (Invalid Req), -32601 (Not Found), -32602 (Invalid Params)
    message: String,
}

#[derive(Serialize)] // Khuôn gói tin trả về: chỉ có result HOẶC error (không bao giờ có cả hai)
struct RpcResponse {
    jsonrpc: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")] // Ẩn trường result nếu đang trả lỗi
    result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")] // Ẩn trường error nếu thành công
    error: Option<RpcError>,
    id: Value,
}

impl RpcResponse {
    fn ok(id: Value, result: Value) -> Self {
        // Tạo nhanh gói phản hồi thành công
        Self {
            jsonrpc: "2.0",
            result: Some(result),
            error: None,
            id,
        }
    }

    fn err(id: Value, code: i32, msg: &str) -> Self {
        // Tạo nhanh gói phản hồi lỗi
        Self {
            jsonrpc: "2.0",
            result: None,
            error: Some(RpcError {
                code,
                message: msg.to_string(),
            }),
            id,
        }
    }
}

async fn handle_rpc(Json(req): Json<RpcRequest>) -> Json<RpcResponse> { // Endpoint duy nhất POST /rpc
    if req.jsonrpc != "2.0" {
        return Json(RpcResponse::err(req.id, -32600, "Invalid Request: jsonrpc phai la 2.0"));
    }

    let resp = match req.method.as_str() { // Định tuyến theo tên method thay vì URL như REST
        "ping" => RpcResponse::ok(req.id, json!("pong")),

        "sys.status" => RpcResponse::ok(
            req.id,
            json!({
                "daemon": "jsonrpc-daemon",
                "uptime_sec": 1240,
                "cpu_percent": 18
            }),
        ),

        "math.add" => { // Đọc tham số a, b từ params: {"a": 10, "b": 25}
            let a = req.params.get("a").and_then(Value::as_f64);
            let b = req.params.get("b").and_then(Value::as_f64);
            match (a, b) {
                (Some(x), Some(y)) => RpcResponse::ok(req.id, json!(x + y)),
                _ => RpcResponse::err(req.id, -32602, "Invalid params: can truyen {a, b} dang so"),
            }
        }

        _ => RpcResponse::err(req.id, -32601, "Method not found"), // Mã lỗi chuẩn khi gọi sai tên hàm
    };

    Json(resp)
}

#[tokio::main]
async fn main() {
    let app = Router::new().route("/rpc", post(handle_rpc)); // Chỉ cần duy nhất 1 route POST /rpc

    let listener = tokio::net::TcpListener::bind("127.0.0.1:8096")
        .await
        .unwrap();
    println!("JSON-RPC 2.0 Daemon dang chay tai http://127.0.0.1:8096/rpc");
    axum::serve(listener, app).await.unwrap();
}

// 4. Chạy và kiểm tra
// Chạy server ở cửa sổ PowerShell 1:

// PowerShell


// cargo run
// Mở cửa sổ PowerShell 2 test lần lượt 3 lệnh (gọi hàm math.add, sys.status, và test lỗi gọi sai tên hàm):

// PowerShell


// # 1. Gọi math.add
// Invoke-RestMethod -Uri http://127.0.0.1:8096/rpc -Method Post -ContentType "application/json" -Body '{"jsonrpc":"2.0","method":"math.add","params":{"a":15,"b":27},"id":1}'

// # 2. Gọi sys.status
// Invoke-RestMethod -Uri http://127.0.0.1:8096/rpc -Method Post -ContentType "application/json" -Body '{"jsonrpc":"2.0","method":"sys.status","id":2}'

// # 3. Gọi sai tên hàm -> nhận mã lỗi -32601
// Invoke-RestMethod -Uri http://127.0.0.1:8096/rpc -Method Post -ContentType "application/json"

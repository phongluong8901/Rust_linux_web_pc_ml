// // Sang Bước 2: Batch Request (gửi mảng nhiều lệnh cùng lúc) & Notification (gửi lệnh không cần phản hồi).

// Theo chuẩn JSON-RPC 2.0:

// Notification: Gói tin không có trường id. Server vẫn thực thi lệnh (vd: ghi log, gửi sự kiện) nhưng không trả về phản hồi (204 No Content).

// Batch Request: Client gửi 1 mảng [req1, req2, req3] trong 1 HTTP POST duy nhất. Server xử lý hết rồi gom các kết quả (bỏ qua Notification) trả về thành 1 mảng JSON.

use axum::{
    http::StatusCode,       // [M] Trả mã 204 No Content khi chỉ có Notification
    response::IntoResponse, // [M] Cho phép trả về linh hoạt: 1 object, 1 mảng, hoặc 204 rỗng
    routing::post,
    Json,
    Router,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Deserialize)]
struct RpcRequest {
    jsonrpc: String,
    method: String,
    #[serde(default)]
    params: Value,
    id: Option<Value>, // [M] Đổi sang Option: None = Notification (không cần trả lời)
}

#[derive(Serialize)]
struct RpcError {
    code: i32,
    message: String,
}

#[derive(Serialize)]
struct RpcResponse {
    jsonrpc: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<RpcError>,
    id: Value,
}

impl RpcResponse {
    fn ok(id: Value, result: Value) -> Self {
        Self {
            jsonrpc: "2.0",
            result: Some(result),
            error: None,
            id,
        }
    }

    fn err(id: Value, code: i32, msg: &str) -> Self {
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

fn process_single(req: RpcRequest) -> Option<RpcResponse> { // [M] Tách logic xử lý 1 lệnh; trả None nếu là Notification
    if req.jsonrpc != "2.0" {
        return req.id.map(|id| RpcResponse::err(id, -32600, "Invalid Request: jsonrpc phai la 2.0"));
    }

    let result = match req.method.as_str() {
        "ping" => Ok(json!("pong")),

        "sys.status" => Ok(json!({
            "daemon": "jsonrpc-daemon",
            "uptime_sec": 1240,
            "cpu_percent": 18
        })),

        "math.add" => {
            let a = req.params.get("a").and_then(Value::as_f64);
            let b = req.params.get("b").and_then(Value::as_f64);
            match (a, b) {
                (Some(x), Some(y)) => Ok(json!(x + y)),
                _ => Err((-32602, "Invalid params: can truyen {a, b} dang so")),
            }
        }

        "log.write" => { // [M] Lệnh chuyên dùng để test Notification (in thẳng ra console server)
            let msg = req.params.get("msg").and_then(Value::as_str).unwrap_or("(rong)");
            println!("[Daemon Log] {}", msg);
            Ok(json!("logged"))
        }

        _ => Err((-32601, "Method not found")),
    };

    let id = req.id?; // [M] Nếu không có id (Notification) -> dừng ngay và trả None (không gửi phản hồi)

    Some(match result {
        Ok(val) => RpcResponse::ok(id, val),
        Err((code, msg)) => RpcResponse::err(id, code, msg),
    })
}

async fn handle_rpc(Json(payload): Json<Value>) -> impl IntoResponse { // [M] Nhận Value thô để phân biệt 1 lệnh hay 1 mảng Batch
    match payload {
        Value::Array(items) => { // [M] Nhánh xử lý Batch Request
            if items.is_empty() {
                return Json(RpcResponse::err(Value::Null, -32600, "Invalid Request: batch rong")).into_response();
            }

            let mut responses = Vec::new();
            for item in items {
                match serde_json::from_value::<RpcRequest>(item) {
                    Ok(req) => {
                        if let Some(resp) = process_single(req) { // [M] Chỉ gom kết quả của lệnh có id
                            responses.push(resp);
                        }
                    }
                    Err(_) => responses.push(RpcResponse::err(Value::Null, -32600, "Invalid Request")),
                }
            }

            if responses.is_empty() { // [M] Nếu cả mảng toàn Notification -> trả 204 No Content
                StatusCode::NO_CONTENT.into_response()
            } else {
                Json(responses).into_response()
            }
        }

        single => match serde_json::from_value::<RpcRequest>(single) { // [M] Nhánh xử lý 1 lệnh đơn lẻ
            Ok(req) => match process_single(req) {
                Some(resp) => Json(resp).into_response(),
                None => StatusCode::NO_CONTENT.into_response(), // [M] Notification đơn lẻ -> 204 No Content
            },
            Err(_) => Json(RpcResponse::err(Value::Null, -32600, "Invalid Request")).into_response(),
        },
    }
}

#[tokio::main]
async fn main() {
    let app = Router::new().route("/rpc", post(handle_rpc));

    let listener = tokio::net::TcpListener::bind("127.0.0.1:8096")
        .await
        .unwrap();
    println!("JSON-RPC 2.0 Daemon dang chay tai http://127.0.0.1:8096/rpc");
    axum::serve(listener, app).await.unwrap();
}

// 2. Chạy và kiểm tra
// Tắt server cũ (Ctrl + C) rồi chạy lại cargo run. Ở cửa sổ PowerShell 2, test 2 tình huống:

// PowerShell


// # 1. Test Notification (không có id -> Server in [Daemon Log], Client không nhận body)
// Invoke-RestMethod -Uri http://127.0.0.1:8096/rpc -Method Post -ContentType "application/json" -Body '{"jsonrpc":"2.0","method":"log.write","params":{"msg":"Worker da khoi dong"}}'

// # 2. Test Batch Request (gửi 3 lệnh 1 lúc: 1 Notification + 2 Request -> chỉ trả về mảng 2 kết quả)
// $batch = '[
//   {"jsonrpc":"2.0","method":"log.write","params":{"msg":"Dang chay batch..."}},
//   {"jsonrpc":"2.0","method":"ping","id":10},
//   {"jsonrpc":"2.0","method":"math.add","params":{"a":100,"b":23},"id":11}
// ]'
// Invoke-RestMethod -Uri http://127.0.0.1:8096/rpc -Method Post -ContentType "application/json" -Bod
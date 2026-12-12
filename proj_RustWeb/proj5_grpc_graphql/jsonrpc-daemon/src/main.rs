// Sang Bước 3 (bước cuối của jsonrpc-daemon): JSON-RPC over WebSocket — gửi lệnh 2 chiều trên 1 kết nối mở liên tục, đồng thời daemon tự đẩy thông báo (Server Notification) về Client mỗi 3 giây.

// Ta dùng tokio::select! trong handle_socket để vừa lắng nghe lệnh từ Client, vừa đẩy daemon.heartbeat song song, kèm sẵn 1 trang test tại GET / để bấm thử ngay trên trình duyệt.

use axum::{
    extract::ws::{Message, WebSocket, WebSocketUpgrade}, // [M] Xử lý nâng cấp và đọc/ghi khung WebSocket
    http::StatusCode,
    response::{Html, IntoResponse}, // [M] Thêm Html để trả trang test nhanh tại GET /
    routing::{get, post},           // [M] Thêm route GET cho / và /ws
    Json,
    Router,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::time::Duration; // [M] Nhịp đẩy heartbeat mỗi 3 giây

#[derive(Deserialize)]
struct RpcRequest {
    jsonrpc: String,
    method: String,
    #[serde(default)]
    params: Value,
    id: Option<Value>,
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

fn process_single(req: RpcRequest) -> Option<RpcResponse> {
    if req.jsonrpc != "2.0" {
        return req
            .id
            .map(|id| RpcResponse::err(id, -32600, "Invalid Request: jsonrpc phai la 2.0"));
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

        "log.write" => {
            let msg = req
                .params
                .get("msg")
                .and_then(Value::as_str)
                .unwrap_or("(rong)");
            println!("[Daemon Log] {}", msg);
            Ok(json!("logged"))
        }

        _ => Err((-32601, "Method not found")),
    };

    let id = req.id?;

    Some(match result {
        Ok(val) => RpcResponse::ok(id, val),
        Err((code, msg)) => RpcResponse::err(id, code, msg),
    })
}


async fn handle_rpc(Json(payload): Json<Value>) -> impl IntoResponse {
    match payload {
        Value::Array(items) => {
            if items.is_empty() {
                return Json(RpcResponse::err(Value::Null, -32600, "Invalid Request: batch rong")).into_response();
            }

            let mut responses = Vec::new();
            for item in items {
                match serde_json::from_value::<RpcRequest>(item) {
                    Ok(req) => {
                        if let Some(resp) = process_single(req) {
                            responses.push(resp);
                        }
                    }
                    Err(_) => responses.push(RpcResponse::err(Value::Null, -32600, "Invalid Request")),
                }
            }

            if responses.is_empty() {
                StatusCode::NO_CONTENT.into_response()
            } else {
                Json(responses).into_response()
            }
        }

        single => match serde_json::from_value::<RpcRequest>(single) {
            Ok(req) => match process_single(req) {
                Some(resp) => Json(resp).into_response(),
                None => StatusCode::NO_CONTENT.into_response(),
            },
            Err(_) => Json(RpcResponse::err(Value::Null, -32600, "Invalid Request")).into_response(),
        },
    }
}

fn process_ws_text(text: &str) -> Option<String> { // [M] Xử lý chuỗi JSON-RPC nhận qua WebSocket
    let req: RpcRequest = match serde_json::from_str(text) {
        Ok(r) => r,
        Err(_) => {
            let err = RpcResponse::err(Value::Null, -32700, "Parse error"); // [M] Mã lỗi chuẩn khi JSON sai cú pháp
            return Some(serde_json::to_string(&err).unwrap());
        }
    };
    process_single(req).map(|resp| serde_json::to_string(&resp).unwrap())
}

async fn ws_handler(ws: WebSocketUpgrade) -> impl IntoResponse { // [M] Nâng cấp HTTP GET /ws lên WebSocket
    ws.on_upgrade(handle_socket)
}

async fn handle_socket(mut socket: WebSocket) { // [M] Vòng lặp 2 chiều: vừa nhận RPC, vừa đẩy Notification
    println!("[WS] Client da ket noi.");
    let mut ticker = tokio::time::interval(Duration::from_secs(3)); // [M] Tự động đẩy sự kiện mỗi 3 giây
    let mut tick: u64 = 0;

    loop {
        tokio::select! { // [M] Chờ đồng thời 2 nhánh: hết 3 giây HOẶC có tin nhắn từ Client
            _ = ticker.tick() => {
                tick += 1;
                let notif = json!({ // [M] Server Notification (không có id) theo chuẩn JSON-RPC 2.0
                    "jsonrpc": "2.0",
                    "method": "daemon.heartbeat",
                    "params": { "tick": tick, "cpu_percent": 15 + (tick * 7) % 30 }
                });
                if socket.send(Message::Text(notif.to_string().into())).await.is_err() {
                    break; // [M] Client đã đóng kết nối -> thoát vòng lặp
                }
            }
            msg = socket.recv() => {
                match msg {
                    Some(Ok(Message::Text(text))) => {
                        if let Some(reply) = process_ws_text(&text) { // [M] Trả kết quả nếu không phải Notification
                            if socket.send(Message::Text(reply.into())).await.is_err() {
                                break;
                            }
                        }
                    }
                    Some(Ok(Message::Close(_))) | None => break, // [M] Client ngắt kết nối
                    _ => {}
                }
            }
        }
    }
    println!("[WS] Client da ngat ket noi.");
}

async fn test_page() -> Html<&'static str> { // [M] Trang HTML tối giản để test JSON-RPC over WebSocket
    Html(r#"<!DOCTYPE html>
<html lang="vi">
<head><meta charset="UTF-8"><title>JSON-RPC over WebSocket</title></head>
<body style="font-family:sans-serif;max-width:720px;margin:24px auto">
  <h2>JSON-RPC 2.0 over WebSocket</h2>
  <button onclick='send({"jsonrpc":"2.0","method":"ping","id":1})'>Gui ping</button>
  <button onclick='send({"jsonrpc":"2.0","method":"math.add","params":{"a":12,"b":30},"id":2})'>Gui math.add</button>
  <button onclick='send({"jsonrpc":"2.0","method":"log.write","params":{"msg":"Hello tu WS!"}})'>Gui Notification</button>
  <pre id="log" style="background:#111;color:#0f0;padding:12px;height:360px;overflow:auto"></pre>
  <script>
    const log = document.getElementById("log");
    const ws = new WebSocket("ws://127.0.0.1:8096/ws");
    const add = (t) => { log.textContent += t + "\n"; log.scrollTop = log.scrollHeight; };
    ws.onopen = () => add("[OPEN] Da ket noi ws://127.0.0.1:8096/ws");
    ws.onmessage = (e) => add("<- " + e.data);
    function send(obj) { const s = JSON.stringify(obj); add("-> " + s); ws.send(s); }
  </script>
</body>
</html>"#)
}

#[tokio::main]
async fn main() {
    let app = Router::new()
        .route("/", get(test_page))      // [M] Trang test trên trình duyệt
        .route("/rpc", post(handle_rpc)) // HTTP JSON-RPC 2.0 (hỗ trợ cả Batch)
        .route("/ws", get(ws_handler));  // [M] WebSocket JSON-RPC 2.0 (2 chiều)

    let listener = tokio::net::TcpListener::bind("127.0.0.1:8096")
        .await
        .unwrap();
    println!("JSON-RPC 2.0 Daemon: http://127.0.0.1:8096 (HTTP /rpc & WS /ws)");
    axum::serve(listener, app).await.unwrap();
}

// 3. Chạy và kiểm tra
// Tắt server cũ (Ctrl + C) rồi chạy lại:

// PowerShell


// cargo run
// Mở trình duyệt tại [http://127.0.0.1:8096](http://127.0.0.1:8096):

// Để yên vài giây sẽ thấy daemon tự đẩy gói daemon.heartbeat xuống mỗi 3 giây.

// Bấm Gui ping, Gui math.add để nhận phản hồi tức thì xen kẽ giữa các nhịp heartbeat.

// Bấm Gui Notification — màn hình trình duyệt không nhận phản hồi nhưng cửa sổ PowerShell của server sẽ in [Daemon Log] Hello tu WS!.
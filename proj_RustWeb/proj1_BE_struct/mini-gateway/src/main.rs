// Sang Bước 4 (Bước cuối của mini-gateway): Định tuyến đa dịch vụ (Multi-Service Routing) & Cắt Prefix.

// Gateway sẽ điều phối lưu lượng tới 2 backend độc lập dựa theo tiền tố đường dẫn:

// /auth/* ➔ cắt bỏ /auth và chuyển tiếp sang Auth-Service (127.0.0.1:9001) (ví dụ: /auth/login ➔ [http://127.0.0.1:9001/login](http://127.0.0.1:9001/login)).

// /ai/* ➔ cắt bỏ /ai và chuyển tiếp sang AI-Service (127.0.0.1:9002) (ví dụ: /ai/chat ➔ [http://127.0.0.1:9002/chat](http://127.0.0.1:9002/chat)).

// Đường dẫn lạ không khớp luật nào ➔ Gateway tự trả 404 Not Found.

use axum::{
    body::{to_bytes, Body},
    extract::{ConnectInfo, Request, State},
    http::{HeaderName, HeaderValue, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    Router,
};
use reqwest::Client;
use std::{
    collections::HashMap,
    net::{IpAddr, SocketAddr},
    sync::{Arc, Mutex},
    time::Instant,
};
use tokio::net::TcpListener;

struct TokenBucket {
    tokens: f64,
    last_refill: Instant,
}

struct RateLimiter {
    capacity: f64,
    refill_rate: f64,
    buckets: Mutex<HashMap<IpAddr, TokenBucket>>,
}

impl RateLimiter {
    fn new(capacity: f64, refill_rate: f64) -> Self {
        Self {
            capacity,
            refill_rate,
            buckets: Mutex::new(HashMap::new()),
        }
    }

    fn check(&self, ip: IpAddr) -> Option<u32> {
        let mut map = self.buckets.lock().unwrap();
        let now = Instant::now();

        let bucket = map.entry(ip).or_insert(TokenBucket {
            tokens: self.capacity,
            last_refill: now,
        });

        let elapsed = now.duration_since(bucket.last_refill).as_secs_f64();
        bucket.tokens = (bucket.tokens + elapsed * self.refill_rate).min(self.capacity);
        bucket.last_refill = now;

        if bucket.tokens >= 1.0 {
            bucket.tokens -= 1.0;
            Some(bucket.tokens.floor() as u32)
        } else {
            None
        }
    }
}

#[derive(Clone)]
struct GatewayState {
    client: Client,
    routes: Arc<Vec<(String, String)>>, // [M] Thay 1 upstream cố định bằng bảng định tuyến (prefix, target_url)
    limiter: Arc<RateLimiter>,
    api_key: Arc<String>,
}

fn resolve_upstream(routes: &[(String, String)], path_and_query: &str) -> Option<String> { // [M] Tìm backend đích và cắt bỏ prefix
    let (path, query) = match path_and_query.split_once('?') { // [M] Tách riêng phần path và query string (?a=1)
        Some((p, q)) => (p, Some(q)), // [M] Trường hợp URL có tham số query
        None => (path_and_query, None), // [M] Trường hợp URL không có query
    };

    for (prefix, target_base) in routes { // [M] Duyệt qua từng luật định tuyến đã cấu hình
        if path == prefix || path.starts_with(&format!("{}/", prefix)) { // [M] Khớp chính xác prefix (vd: /auth hoặc /auth/...)
            let stripped = &path[prefix.len()..]; // [M] Cắt bỏ phần prefix khỏi đường dẫn gốc
            let new_path = if stripped.is_empty() { "/" } else { stripped }; // [M] Nếu sau khi cắt bị rỗng thì gán thành "/"
            return Some(match query { // [M] Ghép URL backend mới kèm lại query string nếu có
                Some(q) => format!("{}{}?{}", target_base, new_path, q),
                None => format!("{}{}", target_base, new_path),
            });
        }
    }
    None // [M] Không khớp bất kỳ service nào
}

async fn auth_and_metrics_middleware(
    State(state): State<GatewayState>,
    req: Request,
    next: Next,
) -> Response {
    let start = Instant::now();

    let provided_key = req
        .headers()
        .get("x-api-key")
        .and_then(|v| v.to_str().ok());

    if provided_key != Some(state.api_key.as_str()) {
        return (
            StatusCode::UNAUTHORIZED,
            "401 Unauthorized: Thieu hoac sai x-api-key!\n",
        )
            .into_response();
    }

    let mut resp = next.run(req).await;
    let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
    if let Ok(val) = HeaderValue::from_str(&format!("{:.2}", elapsed_ms)) {
        resp.headers_mut()
            .insert(HeaderName::from_static("x-gateway-latency-ms"), val);
    }
    resp
}

async fn rate_limit_middleware(
    State(state): State<GatewayState>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    req: Request,
    next: Next,
) -> Response {
    match state.limiter.check(addr.ip()) {
        Some(remaining) => {
            let mut resp = next.run(req).await;
            if let Ok(val) = HeaderValue::from_str(&remaining.to_string()) {
                resp.headers_mut()
                    .insert(HeaderName::from_static("x-ratelimit-remaining"), val);
            }
            resp
        }
        None => (
            StatusCode::TOO_MANY_REQUESTS,
            "429 Too Many Requests: Ban gui qua nhanh, vui long thu lai sau!\n",
        )
            .into_response(),
    }
}

async fn proxy_handler(State(state): State<GatewayState>, req: Request) -> Response {
    let method = req.method().clone();
    let path_and_query = req
        .uri()
        .path_and_query()
        .map(|pq| pq.as_str())
        .unwrap_or("/");

    let target_url = match resolve_upstream(&state.routes, path_and_query) { // [M] Tra bảng định tuyến lấy URL backend đích
        Some(url) => url, // [M] Tìm thấy service phù hợp
        None => return (StatusCode::NOT_FOUND, "404 Not Found: Khong co service phu hop!\n").into_response(), // [M] Trả 404 nếu sai route
    };

    let mut req_builder = state.client.request(method, &target_url);
    for (name, value) in req.headers() {
        if name != axum::http::header::HOST {
            req_builder = req_builder.header(name, value);
        }
    }

    let body_bytes = match to_bytes(req.into_body(), 10 * 1024 * 1024).await {
        Ok(b) => b,
        Err(_) => return (StatusCode::PAYLOAD_TOO_LARGE, "Body qua lon").into_response(),
    };
    if !body_bytes.is_empty() {
        req_builder = req_builder.body(body_bytes);
    }

    let upstream_resp = match req_builder.send().await {
        Ok(resp) => resp,
        Err(e) => {
            return (
                StatusCode::BAD_GATEWAY,
                format!("Upstream khong phan hoi: {}", e),
            )
                .into_response();
        }
    };

    let status = upstream_resp.status();
    let mut resp_builder = Response::builder().status(status);
    for (name, value) in upstream_resp.headers() {
        resp_builder = resp_builder.header(name, value);
    }
    resp_builder = resp_builder.header(
        HeaderName::from_static("x-powered-by"),
        HeaderValue::from_static("mini-gateway-rust"),
    );

    let resp_bytes = upstream_resp.bytes().await.unwrap_or_default();
    resp_builder
        .body(Body::from(resp_bytes))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

async fn run_mock_backend(port: u16, service_name: &'static str) { // [M] Thêm tham số port và tên để bật nhiều backend giả lập
    let app = Router::new().fallback(move |req: Request| async move { // [M] Dùng move để chuyển service_name vào closure
        let info = format!("[{} - {}] Nhan {} tai {}\n", service_name, port, req.method(), req.uri()); // [M] In kèm tên service và cổng
        (StatusCode::OK, info)
    });

    let listener = TcpListener::bind(format!("127.0.0.1:{}", port)).await.unwrap(); // [M] Bind theo cổng truyền vào
    println!("{} dang chay tai http://127.0.0.1:{}", service_name, port); // [M] Log thông tin từng service
    axum::serve(listener, app).await.unwrap();
}

#[tokio::main]
async fn main() {
    tokio::spawn(run_mock_backend(9001, "Auth-Service")); // [M] Bật Auth-Service ở cổng 9001
    tokio::spawn(run_mock_backend(9002, "AI-Service")); // [M] Bật AI-Service ở cổng 9002

    let state = GatewayState {
        client: Client::new(),
        routes: Arc::new(vec![ // [M] Khai báo danh sách các tuyến đường dịch vụ
            ("/auth".to_string(), "http://127.0.0.1:9001".to_string()), // [M] /auth/* đẩy sang cổng 9001
            ("/ai".to_string(), "http://127.0.0.1:9002".to_string()), // [M] /ai/* đẩy sang cổng 9002
        ]),
        limiter: Arc::new(RateLimiter::new(10.0, 2.0)), // [M] Nâng giới hạn lên 10 burst, hồi 2 token/giây để dễ test
        api_key: Arc::new("secret-123".to_string()),
    };

    let app = Router::new()
        .fallback(proxy_handler)
        .layer(middleware::from_fn_with_state(
            state.clone(),
            rate_limit_middleware,
        ))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            auth_and_metrics_middleware,
        ))
        .with_state(state);

    let listener = TcpListener::bind("127.0.0.1:3000").await.unwrap();
    println!("Mini Gateway dang chay tai http://127.0.0.1:3000 (/auth -> 9001, /ai -> 9002)"); // [M] Cập nhật log khởi động

    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .await
    .unwrap();
}

// 2. Chạy và kiểm tra định tuyến
// Terminal 1:

// PowerShell


// cargo run
// Terminal 2:

// PowerShell


// # 1. Gọi sang Auth-Service (cổng 9001 nhận đường dẫn đã cắt /auth -> /login)
// curl.exe -H "x-api-key: secret-123" http://127.0.0.1:3000/auth/login

// # 2. Gọi sang AI-Service (cổng 9002 nhận /chat?model=qwen)
// curl.exe -H "x-api-key: secret-123" "http://127.0.0.1:3000/ai/chat?model=qwen"

// # 3. Gọi đường dẫn không tồn tại -> Gateway tự chặn 404 Not Found
// curl.exe -i -H "x-api-key: secret-123" http://127.0.0.1:3000/billing/invoice
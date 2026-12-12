// Sang Bước 3: Middleware Xác thực (x-api-key) & Đo độ trễ (x-gateway-latency-ms).

// Luồng chạy của request qua các lớp (từ ngoài vào trong):Client ➔ auth_and_metrics_middleware (kiểm tra key + bấm giờ) ➔ rate_limit_middleware ➔ proxy_handler ➔ Backend 9001.
// (Đặt Auth ở vòng ngoài cùng để request sai key bị chặn 401 ngay lập tức, không làm tốn token của Rate Limiter.)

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
    upstream_url: Arc<String>,
    limiter: Arc<RateLimiter>,
    api_key: Arc<String>, // [M] Lưu API Key hợp lệ trong State dùng chung
}

async fn auth_and_metrics_middleware( // [M] Middleware kiểm tra API Key và đo độ trễ
    State(state): State<GatewayState>, // [M] Lấy State để đọc api_key
    req: Request, // [M] Request gốc từ client
    next: Next, // [M] Tầng xử lý tiếp theo (rate_limit_middleware)
) -> Response {
    let start = Instant::now(); // [M] Bấm giờ ngay khi request chạm cổng Gateway

    let provided_key = req
        .headers()
        .get("x-api-key") // [M] Đọc header x-api-key từ client
        .and_then(|v| v.to_str().ok()); // [M] Chuyển giá trị header sang &str

    if provided_key != Some(state.api_key.as_str()) { // [M] So khớp với API Key cấu hình sẵn
        return (
            StatusCode::UNAUTHORIZED, // [M] Sai hoặc thiếu key -> trả mã lỗi 401
            "401 Unauthorized: Thieu hoac sai x-api-key!\n",
        )
            .into_response();
    }

    let mut resp = next.run(req).await; // [M] Hợp lệ -> đi tiếp qua Rate Limiter và Proxy
    let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0; // [M] Tính tổng thời gian xử lý (ms)
    if let Ok(val) = HeaderValue::from_str(&format!("{:.2}", elapsed_ms)) { // [M] Format 2 số thập phân
        resp.headers_mut()
            .insert(HeaderName::from_static("x-gateway-latency-ms"), val); // [M] Gắn header độ trễ
    }
    resp // [M] Trả Response hoàn chỉnh về client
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

    let target_url = format!("{}{}", state.upstream_url, path_and_query);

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

async fn run_mock_backend() {
    let app = Router::new().fallback(|req: Request| async move {
        let info = format!("[Backend 9001] Nhan {} tai {}\n", req.method(), req.uri());
        (StatusCode::OK, info)
    });

    let listener = TcpListener::bind("127.0.0.1:9001").await.unwrap();
    println!("Mock Backend dang chay tai http://127.0.0.1:9001");
    axum::serve(listener, app).await.unwrap();
}

#[tokio::main]
async fn main() {
    tokio::spawn(run_mock_backend());

    let state = GatewayState {
        client: Client::new(),
        upstream_url: Arc::new("http://127.0.0.1:9001".to_string()),
        limiter: Arc::new(RateLimiter::new(5.0, 1.0)),
        api_key: Arc::new("secret-123".to_string()), // [M] Khai báo API Key mẫu
    };

    let app = Router::new()
        .fallback(proxy_handler)
        .layer(middleware::from_fn_with_state(
            state.clone(),
            rate_limit_middleware,
        ))
        .layer(middleware::from_fn_with_state( // [M] Bọc lớp Auth + Latency ở ngoài cùng
            state.clone(),
            auth_and_metrics_middleware,
        ))
        .with_state(state);

    let listener = TcpListener::bind("127.0.0.1:3000").await.unwrap();
    println!("Mini Gateway dang chay tai http://127.0.0.1:3000 -> http://127.0.0.1:9001");

    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .await
    .unwrap();
}

// . Chạy và kiểm tra
// Terminal 1:

// PowerShell


// cargo run
// Terminal 2:

// PowerShell


// # 1. Gửi không có API Key -> bị chặn 401 Unauthorized
// curl.exe -i http://127.0.0.1:3000/api/users

// # 2. Gửi kèm header x-api-key đúng -> 200 OK + xem header x-gateway-latency-ms
// curl.exe -i -H "x-api-key: secret-123" http://127.0.0.1:3000/api/users
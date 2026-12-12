// Sang Bước 2: Middleware Rate Limiter (Token Bucket theo IP).

// Cơ chế hoạt động:

// Mỗi IP được cấp một "xô" chứa tối đa 5 token (capacity = 5.0), tự động nạp lại 1 token/giây (refill_rate = 1.0).

// Mỗi request đi qua Middleware sẽ lấy 1 token. Nếu còn token → cho đi tiếp sang proxy_handler và gắn header x-ratelimit-remaining. Nếu hết token → chặn ngay ở cổng Gateway và trả về 429 Too Many Requests (backend ở cổng 9001 không bị đụng tới).

// Không cần thêm crate mới trong Cargo.toml — dùng thẳng std::sync::Mutex (khóa chỉ giữ vài nano-giây để tính toán, không .await bên trong).

use axum::{
    body::{to_bytes, Body},
    extract::{ConnectInfo, Request, State}, // [M] Thêm ConnectInfo để lấy IP của client
    http::{HeaderName, HeaderValue, StatusCode},
    middleware::{self, Next}, // [M] Nhập middleware và Next để viết lớp chặn trước handler
    response::{IntoResponse, Response},
    Router,
};
use reqwest::Client;
use std::{
    collections::HashMap, // [M] Lưu xô token riêng biệt cho từng IP
    net::{IpAddr, SocketAddr}, // [M] Kiểu địa chỉ IP và IP+Port của client
    sync::{Arc, Mutex}, // [M] Thêm Mutex khóa an toàn đa luồng cho HashMap
    time::Instant, // [M] Đo thời gian trôi qua để tính lượng token hồi phục
};
use tokio::net::TcpListener;

struct TokenBucket { // [M] Đại diện cho "xô token" của 1 IP
    tokens: f64, // [M] Số token hiện còn (dùng f64 để nạp mượt theo phần lẻ giây)
    last_refill: Instant, // [M] Mốc thời gian gần nhất xô được nạp lại
}

struct RateLimiter { // [M] Bộ quản lý Rate Limit dùng chung cho toàn Gateway
    capacity: f64, // [M] Sức chứa tối đa của xô (burst)
    refill_rate: f64, // [M] Số token nạp thêm mỗi giây
    buckets: Mutex<HashMap<IpAddr, TokenBucket>>, // [M] Bảng ánh xạ IP -> TokenBucket an toàn đa luồng
}

impl RateLimiter { // [M] Các phương thức xử lý của RateLimiter
    fn new(capacity: f64, refill_rate: f64) -> Self { // [M] Khởi tạo RateLimiter
        Self {
            capacity,
            refill_rate,
            buckets: Mutex::new(HashMap::new()), // [M] Khởi tạo HashMap rỗng trong Mutex
        }
    }

    fn check(&self, ip: IpAddr) -> Option<u32> { // [M] Kiểm tra IP: Some(còn lại) hoặc None (bị chặn)
        let mut map = self.buckets.lock().unwrap(); // [M] Khóa Mutex để truy cập HashMap
        let now = Instant::now(); // [M] Lấy mốc thời gian hiện tại

        let bucket = map.entry(ip).or_insert(TokenBucket { // [M] Tìm xô của IP; chưa có thì tạo mới đầy sẵn
            tokens: self.capacity, // [M] Gán đầy token ban đầu
            last_refill: now, // [M] Gán mốc thời gian tạo
        });

        let elapsed = now.duration_since(bucket.last_refill).as_secs_f64(); // [M] Số giây đã trôi qua từ lần gọi trước
        bucket.tokens = (bucket.tokens + elapsed * self.refill_rate).min(self.capacity); // [M] Nạp thêm token, không vượt quá capacity
        bucket.last_refill = now; // [M] Cập nhật lại mốc thời gian nạp

        if bucket.tokens >= 1.0 { // [M] Nếu còn ít nhất 1 token
            bucket.tokens -= 1.0; // [M] Trừ 1 token cho request hiện tại
            Some(bucket.tokens.floor() as u32) // [M] Cho qua và trả về số token nguyên còn lại
        } else {
            None // [M] Hết token -> từ chối
        }
    }
}

#[derive(Clone)]
struct GatewayState {
    client: Client,
    upstream_url: Arc<String>,
    limiter: Arc<RateLimiter>, // [M] Gắn RateLimiter vào State dùng chung
}

async fn rate_limit_middleware( // [M] Middleware chặn request trước khi vào proxy_handler
    State(state): State<GatewayState>, // [M] Lấy State để dùng state.limiter
    ConnectInfo(addr): ConnectInfo<SocketAddr>, // [M] Trích xuất IP+Port của client
    req: Request, // [M] Request gốc từ client
    next: Next, // [M] Đại diện cho tầng xử lý tiếp theo (proxy_handler)
) -> Response {
    match state.limiter.check(addr.ip()) { // [M] Kiểm tra giới hạn theo IP
        Some(remaining) => { // [M] Còn token -> cho đi tiếp
            let mut resp = next.run(req).await; // [M] Chạy tiếp proxy_handler và lấy Response
            if let Ok(val) = HeaderValue::from_str(&remaining.to_string()) { // [M] Chuyển số token còn lại thành HeaderValue
                resp.headers_mut()
                    .insert(HeaderName::from_static("x-ratelimit-remaining"), val); // [M] Gắn header báo số lượt còn lại
            }
            resp // [M] Trả Response về client
        }
        None => ( // [M] Hết token -> chặn ngay tại Gateway, không gọi backend
            StatusCode::TOO_MANY_REQUESTS, // [M] Mã lỗi 429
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
        limiter: Arc::new(RateLimiter::new(5.0, 1.0)), // [M] Tối đa 5 request dồn, hồi 1 token/giây
    };

    let app = Router::new()
        .fallback(proxy_handler)
        .layer(middleware::from_fn_with_state( // [M] Gắn rate_limit_middleware bọc ngoài toàn bộ Router
            state.clone(),
            rate_limit_middleware,
        ))
        .with_state(state);

    let listener = TcpListener::bind("127.0.0.1:3000").await.unwrap();
    println!("Mini Gateway dang chay tai http://127.0.0.1:3000 -> http://127.0.0.1:9001");

    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(), // [M] Bật truyền IP client vào ConnectInfo
    )
    .await
    .unwrap();
}
// 2. Chạy và bắn thử 8 request liên tiếp
// Terminal 1:

// PowerShell


// cargo run
// Terminal 2 (bắn 8 request liên tiếp bằng PowerShell):

// PowerShell


// 1..8 | ForEach-Object {
//     $code = curl.exe -s -o NUL -w "%{http_code}" http://127.0.0.1:3000/api/test
//     Write-Host "Request $_ -> HTTP $code"
// }
// Kết quả đúng sẽ là Request 1–5 ra HTTP 200, còn Request 6–8 bị chặn ngay với HTTP 429. Chờ 2 giây bắn lại sẽ có thêm 2 token HTTP 200.
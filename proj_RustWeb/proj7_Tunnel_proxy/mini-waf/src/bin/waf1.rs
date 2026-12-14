use axum::{
    body::Body,
    extract::{Request, State},
    http::{HeaderName, HeaderValue, StatusCode},
    response::Response,
    routing::any,
    Router,
};
use std::sync::Arc;

struct WafState {
    client: reqwest::Client,
    upstream: String, // Địa chỉ backend nội bộ (http://127.0.0.1:13001)
}

async fn proxy_handler(
    State(state): State<Arc<WafState>>,
    req: Request,
) -> Result<Response, (StatusCode, String)> {
    let method = req.method().clone();
    let path_and_query = req
        .uri()
        .path_and_query()
        .map(|pq| pq.as_str())
        .unwrap_or("/")
        .to_string();
    let target_url = format!("{}{}", state.upstream, path_and_query);

    // 1. Copy toàn bộ headers (bỏ qua header Host để reqwest tự điền theo upstream)
    let mut req_builder = state.client.request(
        reqwest::Method::from_bytes(method.as_str().as_bytes())
            .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?,
        &target_url,
    );

    for (name, value) in req.headers() {
        if name.as_str().eq_ignore_ascii_case("host") {
            continue;
        }
        req_builder = req_builder.header(name.as_str(), value.as_bytes());
    }

    // 2. Đọc body (tối đa 2MB) để lát nữa Bước 2 còn soi SQLi/XSS trước khi chuyển tiếp
    let body_bytes = axum::body::to_bytes(req.into_body(), 2 * 1024 * 1024)
        .await
        .map_err(|e| (StatusCode::BAD_REQUEST, format!("Loi doc body: {e}")))?;

    println!("[WAF Proxy] {} {} -> {}", method, path_and_query, target_url);

    // 3. Gửi request sang Backend nội bộ
    let upstream_resp = req_builder
        .body(body_bytes)
        .send()
        .await
        .map_err(|e| (StatusCode::BAD_GATEWAY, format!("Backend khong phan hoi: {e}")))?;

    // 4. Trả nguyên trạng status, headers và body từ Backend về cho khách
    let status = StatusCode::from_u16(upstream_resp.status().as_u16())
        .unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);

    let mut resp_builder = Response::builder().status(status);
    for (name, value) in upstream_resp.headers() {
        if let (Ok(h_name), Ok(h_val)) = (
            HeaderName::from_bytes(name.as_str().as_bytes()),
            HeaderValue::from_bytes(value.as_bytes()),
        ) {
            resp_builder = resp_builder.header(h_name, h_val);
        }
    }

    let resp_bytes = upstream_resp
        .bytes()
        .await
        .map_err(|e| (StatusCode::BAD_GATEWAY, e.to_string()))?;

    resp_builder
        .body(Body::from(resp_bytes))
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))
}

#[tokio::main]
async fn main() {
    let state = Arc::new(WafState {
        client: reqwest::Client::new(),
        upstream: "http://127.0.0.1:13001".to_string(),
    });

    let app = Router::new()
        .fallback(any(proxy_handler))
        .with_state(state);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:18081")
        .await
        .unwrap();
    println!("[WAF] Reverse Proxy dang chay tai http://127.0.0.1:18081 -> 127.0.0.1:13001");
    axum::serve(listener, app).await.unwrap();
}
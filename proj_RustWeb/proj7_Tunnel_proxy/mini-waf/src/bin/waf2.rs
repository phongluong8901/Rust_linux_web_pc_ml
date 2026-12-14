use axum::{
    body::Body,
    extract::{Request, State},
    http::{HeaderName, HeaderValue, StatusCode},
    response::Response,
    routing::any,
    Router,
};
use regex::Regex; // [M] Dùng Regex biên dịch sẵn để soi payload tốc độ cao
use std::sync::Arc;

struct WafRule { // [M] Cấu trúc 1 luật WAF
    name: &'static str,
    pattern: Regex,
}

struct WafState {
    client: reqwest::Client,
    upstream: String,
    payload_rules: Vec<WafRule>, // [M] Luật soi URI + Query + Body (SQLi, XSS, Path Traversal)
    bot_rule: Regex,             // [M] Luật soi User-Agent của công cụ scan/tấn công
}

// [M] Hàm kiểm tra request trước khi cho đi qua Backend
fn inspect_request(
    state: &WafState,
    user_agent: &str,
    path_and_query: &str,
    body: &str,
) -> Option<String> {
    // 1. Chặn Bot/Scanner qua User-Agent
    if state.bot_rule.is_match(user_agent) {
        return Some(format!("Bad Bot / Scanner (User-Agent: {user_agent})"));
    }

    // 2. Soi URI + Query + Body qua các luật tấn công
    for rule in &state.payload_rules {
        if rule.pattern.is_match(path_and_query) {
            return Some(format!("{} trong URI/Query", rule.name));
        }
        if !body.is_empty() && rule.pattern.is_match(body) {
            return Some(format!("{} trong Body", rule.name));
        }
    }

    None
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

    // [M] Lấy User-Agent trước khi move req
    let user_agent = req
        .headers()
        .get("user-agent")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();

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

    let body_bytes = axum::body::to_bytes(req.into_body(), 2 * 1024 * 1024)
        .await
        .map_err(|e| (StatusCode::BAD_REQUEST, format!("Loi doc body: {e}")))?;

    // [M] Chạy WAF Engine soi request
    let body_str = String::from_utf8_lossy(&body_bytes);
    if let Some(reason) = inspect_request(&state, &user_agent, &path_and_query, &body_str) {
        println!(
            "[WAF BLOCKED 403] {} {} | Ly do: {}",
            method, path_and_query, reason
        );
        return Err((
            StatusCode::FORBIDDEN,
            format!("403 Forbidden - Blocked by mini-waf: {reason}\n"),
        ));
    }

    println!("[WAF ALLOW] {} {} -> {}", method, path_and_query, target_url);

    let upstream_resp = req_builder
        .body(body_bytes)
        .send()
        .await
        .map_err(|e| (StatusCode::BAD_GATEWAY, format!("Backend khong phan hoi: {e}")))?;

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
    // [M] Biên dịch sẵn các luật WAF 1 lần duy nhất lúc khởi động
    let payload_rules = vec![
        WafRule {
            name: "SQL Injection (SQLi)",
            pattern: Regex::new(r"(?i)(union\s+select|or\s+1\s*=\s*1|'--|\bdrop\s+table\b|\bselect\b.+\bfrom\b)").unwrap(),
        },
        WafRule {
            name: "Cross-Site Scripting (XSS)",
            pattern: Regex::new(r"(?i)(<script|javascript:|onerror\s*=|onload\s*=)").unwrap(),
        },
        WafRule {
            name: "Path Traversal",
            pattern: Regex::new(r"(?i)(\.\./|\.\.\\|%2e%2e%2f|%2e%2e\\|/etc/passwd)").unwrap(),
        },
    ];

    let bot_rule = Regex::new(r"(?i)(sqlmap|nikto|nmap|masscan|acunetix|dirbuster)").unwrap();

    let state = Arc::new(WafState {
        client: reqwest::Client::new(),
        upstream: "http://127.0.0.1:13001".to_string(),
        payload_rules,
        bot_rule,
    });

    let app = Router::new()
        .fallback(any(proxy_handler))
        .with_state(state);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:18081")
        .await
        .unwrap();
    println!("[WAF] Reverse Proxy + WAF Engine dang chay tai http://127.0.0.1:18081");
    axum::serve(listener, app).await.unwrap();
}
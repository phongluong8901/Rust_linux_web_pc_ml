use axum::{
    body::Body,
    extract::{ConnectInfo, Request, State},
    http::{HeaderName, HeaderValue, StatusCode},
    response::Response,
    routing::{any, get, post},
    Json, Router,
};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::io::AsyncWriteExt;
use tokio::sync::RwLock;

struct WafRule {
    name: &'static str,
    pattern: Regex,
}

struct WafState {
    client: reqwest::Client,
    upstream: String,
    payload_rules: Vec<WafRule>,
    bot_rule: Regex,
    blocked_ips: RwLock<HashSet<String>>,
    blocked_keywords: RwLock<Vec<String>>,
    log_file: String,
}

#[derive(Deserialize)]
struct IpPayload {
    ip: String,
}

#[derive(Deserialize)]
struct KeywordPayload {
    keyword: String,
}

#[derive(Serialize)]
struct AttackLog {
    timestamp: u64,
    ip: String,
    method: String,
    uri: String,
    user_agent: String,
    reason: String,
}

// Giải mã URL-encoding (%20 -> space, %27 -> ', + -> space) để chống vượt rào WAF
fn url_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(val) = u8::from_str_radix(hex, 16) {
                    out.push(val);
                    i += 3;
                    continue;
                }
            }
        } else if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

// Ghi 1 dòng JSON vào file waf_attacks.jsonl
async fn append_attack_log(log_file: &str, entry: &AttackLog) {
    if let Ok(mut line) = serde_json::to_string(entry) {
        line.push('\n');
        if let Ok(mut file) = tokio::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(log_file)
            .await
        {
            let _ = file.write_all(line.as_bytes()).await;
        }
    }
}

// Kiểm tra cả luật động (IP, từ khóa) lẫn luật tĩnh (Bot, SQLi, XSS, Path Traversal)
async fn inspect_request(
    state: &WafState,
    ip: &str,
    user_agent: &str,
    path_and_query: &str,
    body: &str,
) -> Option<String> {
    let decoded_uri = url_decode(path_and_query);
    let decoded_body = url_decode(body);

    // 1. Luật động: Chặn theo IP
    if state.blocked_ips.read().await.contains(ip) {
        return Some(format!("IP bi chan dong ({ip})"));
    }

    // 2. Luật động: Chặn theo từ khóa tùy chỉnh
    let uri_lower = decoded_uri.to_lowercase();
    let body_lower = decoded_body.to_lowercase();
    for kw in state.blocked_keywords.read().await.iter() {
        if uri_lower.contains(kw) || body_lower.contains(kw) {
            return Some(format!("Tu khoa bi chan dong ('{kw}')"));
        }
    }

    // 3. Luật tĩnh: Chặn Bot/Scanner
    if state.bot_rule.is_match(user_agent) {
        return Some(format!("Bad Bot / Scanner (User-Agent: {user_agent})"));
    }

    // 4. Luật tĩnh: Soi SQLi, XSS, Path Traversal trên dữ liệu đã decode
    for rule in &state.payload_rules {
        if rule.pattern.is_match(&decoded_uri) {
            return Some(format!("{} trong URI/Query", rule.name));
        }
        if !decoded_body.is_empty() && rule.pattern.is_match(&decoded_body) {
            return Some(format!("{} trong Body", rule.name));
        }
    }

    None
}

// --- CÁC API QUẢN TRỊ LUẬT ĐỘNG & XEM LOG ---

async fn block_ip(
    State(state): State<Arc<WafState>>,
    Json(payload): Json<IpPayload>,
) -> String {
    state.blocked_ips.write().await.insert(payload.ip.clone());
    println!("[WAF ADMIN] Da chan nong IP: {}", payload.ip);
    format!("OK: Da them IP '{}' vao danh sach chan.\n", payload.ip)
}

async fn unblock_ip(
    State(state): State<Arc<WafState>>,
    Json(payload): Json<IpPayload>,
) -> String {
    state.blocked_ips.write().await.remove(&payload.ip);
    println!("[WAF ADMIN] Da go chan IP: {}", payload.ip);
    format!("OK: Da go IP '{}' khoi danh sach chan.\n", payload.ip)
}

async fn block_keyword(
    State(state): State<Arc<WafState>>,
    Json(payload): Json<KeywordPayload>,
) -> String {
    let kw = payload.keyword.to_lowercase();
    state.blocked_keywords.write().await.push(kw.clone());
    println!("[WAF ADMIN] Da chan nong tu khoa: {}", kw);
    format!("OK: Da them tu khoa '{}' vao danh sach chan.\n", kw)
}

async fn get_logs(State(state): State<Arc<WafState>>) -> String {
    tokio::fs::read_to_string(&state.log_file)
        .await
        .unwrap_or_else(|_| "Chua co log tan cong nao.\n".to_string())
}

// --- REVERSE PROXY + WAF ---

async fn proxy_handler(
    State(state): State<Arc<WafState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    req: Request,
) -> Result<Response, (StatusCode, String)> {
    let client_ip = addr.ip().to_string();
    let method = req.method().clone();
    let path_and_query = req
        .uri()
        .path_and_query()
        .map(|pq| pq.as_str())
        .unwrap_or("/")
        .to_string();
    let target_url = format!("{}{}", state.upstream, path_and_query);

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

    let body_str = String::from_utf8_lossy(&body_bytes);
    if let Some(reason) =
        inspect_request(&state, &client_ip, &user_agent, &path_and_query, &body_str).await
    {
        println!(
            "[WAF BLOCKED 403] IP={} {} {} | Ly do: {}",
            client_ip, method, path_and_query, reason
        );

        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        append_attack_log(
            &state.log_file,
            &AttackLog {
                timestamp: ts,
                ip: client_ip,
                method: method.to_string(),
                uri: path_and_query,
                user_agent,
                reason: reason.clone(),
            },
        )
        .await;

        return Err((
            StatusCode::FORBIDDEN,
            format!("403 Forbidden - Blocked by mini-waf: {reason}\n"),
        ));
    }

    println!(
        "[WAF ALLOW] IP={} {} {} -> {}",
        client_ip, method, path_and_query, target_url
    );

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
    let payload_rules = vec![
        WafRule {
            name: "SQL Injection (SQLi)",
            pattern: Regex::new(
                r"(?i)(union\s+select|or\s+1\s*=\s*1|'--|\bdrop\s+table\b|\bselect\b.+\bfrom\b)",
            )
            .unwrap(),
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
        blocked_ips: RwLock::new(HashSet::new()),
        blocked_keywords: RwLock::new(Vec::new()),
        log_file: "waf_attacks.jsonl".to_string(),
    });

    let app = Router::new()
        .route("/_waf/block-ip", post(block_ip))
        .route("/_waf/unblock-ip", post(unblock_ip))
        .route("/_waf/block-keyword", post(block_keyword))
        .route("/_waf/logs", get(get_logs))
        .fallback(any(proxy_handler))
        .with_state(state);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:18081")
        .await
        .unwrap();
    println!("[WAF] Dang chay tai http://127.0.0.1:18081 (Log: waf_attacks.jsonl)");

    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .await
    .unwrap();
}

// 3. Chạy và kiểm tra Luật động + Attack Log
// Bật đủ 2 cửa sổ:

// Cửa sổ 1: cargo run --bin backend

// Cửa sổ 2: cargo run --bin waf

// Ở Cửa sổ 3, test lần lượt:

// Test SQLi (dùng %20 thay dấu cách để curl không chặn trước):

// PowerShell


// curl.exe -i "http://127.0.0.1:18081/api/login?user=admin'%20OR%201=1--"
// Chặn nóng từ khóa secret_promo không cần restart WAF:

// PowerShell


// curl.exe -X POST "http://127.0.0.1:18081/_waf/block-keyword" -H "Content-Type: application/json" -d "{\"keyword\":\"secret_promo\"}"
// curl.exe -i "http://127.0.0.1:18081/shop?code=secret_promo"
// (Phải trả ngay 403 Forbidden - Tu khoa bi chan dong ('secret_promo').)

// Chặn nóng chính IP 127.0.0.1, test bị chặn, rồi gỡ chặn:

// PowerShell


// curl.exe -X POST "http://127.0.0.1:18081/_waf/block-ip" -H "Content-Type: application/json" -d "{\"ip\":\"127.0.0.1\"}"
// curl.exe -i "http://127.0.0.1:18081/api/products?id=42"
// curl.exe -X POST "http://127.0.0.1:18081/_waf/unblock-ip" -H "Content-Type: application/json" -d "{\"ip\":\"127.0.0.1\"}"
// Xem lại toàn bộ nhật ký tấn công JSONL:

// PowerShell


// curl.exe "http://127.0.0.1:18081/_waf/logs"
// (Đồng thời file waf_attacks.jsonl cũng đã được lưu thẳng trên ổ đĩa trong thư mục mini-waf.)
use axum::{
    extract::{ConnectInfo, Request, State},
    http::StatusCode,
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use dashmap::DashMap;
use regex::Regex;
use serde::Serialize;
use serde_json::json;
use std::env;
use std::error::Error;
use std::fs::OpenOptions;
use std::io::Write;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

const WAF_LOG_FILE: &str = "waf_events.jsonl";

// Cấu hình Token Bucket: tối đa 5 request burst, nạp lại 1 token mỗi giây
const BUCKET_CAPACITY: f64 = 5.0;
const REFILL_PER_SEC: f64 = 1.0;

// =========================================================================
// 1. CẤU TRÚC LUẬT WAF, TOKEN BUCKET & LOG SỰ KIỆN JSON
// =========================================================================
struct WafRule {
    id: &'static str,
    category: &'static str,
    regex: Regex,
}

struct TokenBucket {
    tokens: f64,
    last_refill: Instant,
}

impl TokenBucket {
    fn new() -> Self {
        Self {
            tokens: BUCKET_CAPACITY,
            last_refill: Instant::now(),
        }
    }

    // Thử lấy 1 token; tự động nạp thêm token theo thời gian đã trôi qua
    fn allow(&mut self) -> bool {
        let now = Instant::now();
        let elapsed = now.duration_since(self.last_refill).as_secs_f64();
        self.tokens = (self.tokens + elapsed * REFILL_PER_SEC).min(BUCKET_CAPACITY);
        self.last_refill = now;

        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            true
        } else {
            false
        }
    }
}

#[derive(Serialize)]
struct WafEventLog {
    timestamp_sec: u64,
    client_ip: String,
    method: String,
    path: String,
    action: &'static str,
    rule_id: Option<&'static str>,
    detail: String,
}

struct WafState {
    backend_addr: SocketAddr,
    rules: Vec<WafRule>,
    // Key là (Client IP, Path chuẩn hóa) -> TokenBucket riêng biệt
    buckets: DashMap<(IpAddr, String), TokenBucket>,
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn write_waf_log(ev: &WafEventLog) {
    println!(
        "[WAF][{}] ip={} {} {} | rule={} | {}",
        ev.action,
        ev.client_ip,
        ev.method,
        ev.path,
        ev.rule_id.unwrap_or("-"),
        ev.detail
    );
    if let Ok(mut file) = OpenOptions::new()
        .create(true)
        .append(true)
        .open(WAF_LOG_FILE)
    {
        if let Ok(line) = serde_json::to_string(ev) {
            let _ = writeln!(file, "{line}");
        }
    }
}

// Giải mã %XX cơ bản (và '+' -> ' ') trước khi khớp regex để chống bypass URL encoding
fn url_decode_lossy(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex_str) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(val) = u8::from_str_radix(hex_str, 16) {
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

fn build_waf_rules() -> Result<Vec<WafRule>, Box<dyn Error>> {
    let raw_rules = [
        (
            "WAF-SQLI-01",
            "SQL Injection",
            r"(?i)(\bunion\b\s+\bselect\b|\bor\b\s+1\s*=\s*1|'--|\bdrop\b\s+\btable\b)",
        ),
        (
            "WAF-XSS-01",
            "Cross-Site Scripting",
            r"(?i)(<\s*script\b|javascript:|onerror\s*=|onload\s*=)",
        ),
        (
            "WAF-LFI-01",
            "Path Traversal",
            r"(?i)(\.\./|\.\.\\|/etc/passwd|windows\\system32)",
        ),
        (
            "WAF-CMDI-01",
            "Command Injection",
            r"(?i)(;\s*(cat|ls|whoami|id|bash|sh|cmd\.exe|powershell)\b|\|\s*(sh|bash)\b)",
        ),
    ];

    let mut rules = Vec::with_capacity(raw_rules.len());
    for (id, category, pat) in raw_rules {
        rules.push(WafRule {
            id,
            category,
            regex: Regex::new(pat)?,
        });
    }
    Ok(rules)
}

// =========================================================================
// 2. WAF + TOKEN BUCKET MIDDLEWARE
// =========================================================================
async fn waf_middleware(
    State(state): State<Arc<WafState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    req: Request,
    next: Next,
) -> Response {
    let client_ip = peer.ip();
    let method = req.method().to_string();
    let raw_uri = req.uri().to_string();
    let path_only = req.uri().path().to_string();

    // Bước 1: Kiểm tra Token Bucket Rate Limiter theo (IP, path)
    let bucket_key = (client_ip, path_only.clone());
    let allowed = {
        let mut entry = state
            .buckets
            .entry(bucket_key)
            .or_insert_with(TokenBucket::new);
        entry.allow()
    };

    if !allowed {
        write_waf_log(&WafEventLog {
            timestamp_sec: now_unix_secs(),
            client_ip: client_ip.to_string(),
            method,
            path: raw_uri,
            action: "RATE_LIMIT",
            rule_id: Some("RL-TOKEN-BUCKET"),
            detail: format!("Vuot nguong {BUCKET_CAPACITY} req burst / {REFILL_PER_SEC} req/s"),
        });
        return (
            StatusCode::TOO_MANY_REQUESTS,
            Json(json!({
                "error": "429 Too Many Requests",
                "reason": "Rate limit exceeded (Token Bucket)"
            })),
        )
            .into_response();
    }

    // Bước 2: Giải mã URL + gom User-Agent / Cookie để quét chữ ký WAF
    let decoded_uri = url_decode_lossy(&raw_uri);
    let ua = req
        .headers()
        .get("user-agent")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let inspect_target = format!("{decoded_uri}\n{ua}");

    for rule in &state.rules {
        if rule.regex.is_match(&inspect_target) {
            write_waf_log(&WafEventLog {
                timestamp_sec: now_unix_secs(),
                client_ip: client_ip.to_string(),
                method,
                path: raw_uri,
                action: "BLOCK_WAF",
                rule_id: Some(rule.id),
                detail: format!("Phat hien {} trong request", rule.category),
            });
            return (
                StatusCode::FORBIDDEN,
                Json(json!({
                    "error": "403 Forbidden",
                    "blocked_by": "mini-waf-ratelimiter",
                    "rule_id": rule.id,
                    "category": rule.category
                })),
            )
                .into_response();
        }
    }

    // Bước 3: Hợp lệ -> ghi log ALLOW và chuyển tiếp xuống Reverse Proxy Handler
    write_waf_log(&WafEventLog {
        timestamp_sec: now_unix_secs(),
        client_ip: client_ip.to_string(),
        method,
        path: raw_uri,
        action: "ALLOW",
        rule_id: None,
        detail: "Forwarded to backend".to_string(),
    });

    next.run(req).await
}

// =========================================================================
// 3. REVERSE PROXY HANDLER (Chuyển tiếp HTTP/1.1 xuống Backend nội bộ)
// =========================================================================
async fn proxy_handler(State(state): State<Arc<WafState>>, req: Request) -> Response {
    let method = req.method().as_str();
    let path_and_query = req
        .uri()
        .path_and_query()
        .map(|pq| pq.as_str())
        .unwrap_or("/");

    let Ok(mut backend) = TcpStream::connect(state.backend_addr).await else {
        return (
            StatusCode::BAD_GATEWAY,
            Json(json!({ "error": "502 Bad Gateway", "detail": "Backend offline" })),
        )
            .into_response();
    };

    let raw_req = format!(
        "{method} {path_and_query} HTTP/1.1\r\nHost: localhost\r\nX-Forwarded-By: mini-waf\r\nConnection: close\r\n\r\n"
    );
    if backend.write_all(raw_req.as_bytes()).await.is_err() {
        return (StatusCode::BAD_GATEWAY, "Loi gui request sang backend").into_response();
    }

    let mut resp_bytes = Vec::new();
    if backend.read_to_end(&mut resp_bytes).await.is_err() {
        return (StatusCode::BAD_GATEWAY, "Loi doc phan hoi tu backend").into_response();
    }

    let resp_text = String::from_utf8_lossy(&resp_bytes);
    let body = resp_text
        .split_once("\r\n\r\n")
        .map(|(_, b)| b.to_string())
        .unwrap_or_else(|| resp_text.into_owned());

    (StatusCode::OK, body).into_response()
}

// =========================================================================
// 4. BACKEND AXUM NỘI BỘ (127.0.0.1:18089)
// =========================================================================
async fn run_backend(addr: SocketAddr) -> Result<(), Box<dyn Error>> {
    let app = Router::new()
        .route(
            "/",
            get(|| async { "[BACKEND OK] Trang chu ung dung web an toan.\n" }),
        )
        .route(
            "/search",
            get(|| async { "[BACKEND OK] Ket qua tim kiem hop le.\n" }),
        )
        .fallback(|| async { "[BACKEND OK] Da nhan request hop le tu WAF Proxy.\n" });

    let listener = TcpListener::bind(addr).await?;
    println!("[BACKEND] Dang lang nghe noi bo tai http://{addr}\n");
    axum::serve(listener, app).await?;
    Ok(())
}

async fn run_waf(listen_addr: SocketAddr, backend_addr: SocketAddr) -> Result<(), Box<dyn Error>> {
    let state = Arc::new(WafState {
        backend_addr,
        rules: build_waf_rules()?,
        buckets: DashMap::new(),
    });

    let app = Router::new()
        .fallback(proxy_handler)
        .layer(middleware::from_fn_with_state(
            Arc::clone(&state),
            waf_middleware,
        ))
        .with_state(state);

    let listener = TcpListener::bind(listen_addr).await?;
    println!("[WAF PROXY] Dang lang nghe tai http://{listen_addr} -> backend http://{backend_addr}");
    println!("  Token Bucket: burst={BUCKET_CAPACITY}, refill={REFILL_PER_SEC}/s | Log: {WAF_LOG_FILE}\n");

    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .await?;
    Ok(())
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = env::args().skip(1).collect();
    let mode = args.first().map(String::as_str).unwrap_or("help");

    let waf_addr: SocketAddr = "127.0.0.1:18088".parse()?;
    let backend_addr: SocketAddr = "127.0.0.1:18089".parse()?;

    match mode {
        "backend" => run_backend(backend_addr).await?,
        "waf" => run_waf(waf_addr, backend_addr).await?,
        _ => {
            println!("mini-waf-ratelimiter - WAF Reverse Proxy (SQLi/XSS/LFI + Token Bucket)");
            println!("Cach dung:");
            println!("  1) Chay Backend   : cargo run -- backend");
            println!("  2) Chay WAF Proxy : cargo run -- waf");
        }
    }
    Ok(())
}


// 4. Chạy và kiểm chứng trên 3 cửa sổ PowerShell
// Terminal 1 (Chạy Backend nội bộ tại 18089):
// cargo run -- backend
// Terminal 2 (Chạy WAF Reverse Proxy tại 18088):
// cargo run -- waf
// Terminal 3 (Test request sạch, SQLi, XSS, Path Traversal và Rate Limit):
// # 1. Request sạch -> 200 OK
// curl.exe -i "http://127.0.0.1:18088/search?q=rust"

// # 2. Thử SQLi (kể cả có URL-encode) -> 403 Forbidden (WAF-SQLI-01)
// curl.exe -i "http://127.0.0.1:18088/search?q=1%20UNION%20SELECT%20password%20FROM%20users"

// # 3. Thử XSS & Path Traversal -> 403 Forbidden
// curl.exe -i "http://127.0.0.1:18088/search?q=<script>alert(1)</script>"
// curl.exe -i "http://127.0.0.1:18088/files?p=../../etc/passwd"

// # 4. Bắn liên tiếp 7 request -> 5 cái đầu qua, 2 cái sau bị 429 Too Many Requests!
// 1..7 | ForEach-Object { curl.exe -s -o NUL -w "Req $_ -> HTTP %{http_code}`n" "http://127.0.0.1:18088/" }

// # 5. Xem log JSON có cấu trúc đã ghi
// Get-Content waf_events.jsonl
// Sang Bước 2 (bước cuối của mini-waf-ratelimiter): nâng cấp WAF lên đủ 3 tính năng thực chiến (không cần thêm crate nào vào Cargo.toml):

// Quét HTTP Request Body (POST/PUT): Đọc tối đa 64 KB body trong middleware, giải mã URL/JSON để bắt SQLi/XSS/CMDi ẩn trong payload gửi lên, rồi chuyển tiếp nguyên vẹn body sang Backend.
// IP Auto-Ban tạm thời: Tự động khóa IP trong 60 giây nếu vi phạm luật WAF $\ge 3$ lần (trả về 403 Forbidden ngay từ cửa ngõ mà không cần chạy regex nữa).
// Endpoint thống kê /_waf/stats: Xem trực tiếp số lượng request ALLOW, BLOCK_WAF, RATE_LIMIT, BANNED và danh sách IP đang bị khóa.

use axum::{
    body::{to_bytes, Body}, // [M] Đọc và tái tạo HTTP Request Body để quét payload POST/PUT
    extract::{ConnectInfo, Request, State},
    http::{header, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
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
use std::sync::atomic::{AtomicU64, Ordering}; // [M] Bộ đếm thống kê thread-safe
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

const WAF_LOG_FILE: &str = "waf_events.jsonl";
const MAX_INSPECT_BODY_BYTES: usize = 64 * 1024; // [M] Giới hạn 64 KB body để chống OOM DoS

// Cấu hình Token Bucket: tối đa 5 request burst, nạp lại 1 token/giây
const BUCKET_CAPACITY: f64 = 5.0;
const REFILL_PER_SEC: f64 = 1.0;

// [M] Cấu hình Auto-Ban: vi phạm WAF >= 3 lần -> khóa IP 60 giây
const BAN_STRIKE_THRESHOLD: u32 = 3;
const BAN_DURATION: Duration = Duration::from_secs(60);

// =========================================================================
// 1. CẤU TRÚC LUẬT WAF, TOKEN BUCKET, AUTO-BAN & THỐNG KÊ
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

// [M] Theo dõi số lần vi phạm WAF và mốc hết hạn khóa của từng IP
struct IpStrikeState {
    strikes: u32,
    banned_until: Option<Instant>,
}

#[derive(Default)]
struct WafStats {
    allowed: AtomicU64,
    blocked_waf: AtomicU64,
    rate_limited: AtomicU64,
    blocked_banned: AtomicU64,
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
    buckets: DashMap<(IpAddr, String), TokenBucket>,
    strikes: DashMap<IpAddr, IpStrikeState>, // [M] Bảng theo dõi IP vi phạm & Auto-Ban
    stats: WafStats,                         // [M] Thống kê thời gian thực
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

// [M] Ghi nhận 1 lần vi phạm WAF; nếu đạt ngưỡng -> kích hoạt Auto-Ban 60 giây
fn record_waf_strike(state: &WafState, ip: IpAddr) -> (u32, bool) {
    let mut entry = state.strikes.entry(ip).or_insert(IpStrikeState {
        strikes: 0,
        banned_until: None,
    });
    entry.strikes += 1;
    if entry.strikes >= BAN_STRIKE_THRESHOLD {
        entry.banned_until = Some(Instant::now() + BAN_DURATION);
        (entry.strikes, true)
    } else {
        (entry.strikes, false)
    }
}

// =========================================================================
// 2. WAF + AUTO-BAN + TOKEN BUCKET + BODY INSPECTION MIDDLEWARE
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

    // Cho phép truy cập endpoint thống kê nội bộ /_waf/stats không bị tính vào rate limit
    if path_only == "/_waf/stats" {
        return next.run(req).await;
    }

    // Bước 1: [M] Kiểm tra IP Auto-Ban trước tiên
    if let Some(mut entry) = state.strikes.get_mut(&client_ip) {
        if let Some(until) = entry.banned_until {
            let now = Instant::now();
            if now < until {
                let remain = until.duration_since(now).as_secs();
                state.stats.blocked_banned.fetch_add(1, Ordering::Relaxed);
                write_waf_log(&WafEventLog {
                    timestamp_sec: now_unix_secs(),
                    client_ip: client_ip.to_string(),
                    method,
                    path: raw_uri,
                    action: "BLOCK_BANNED",
                    rule_id: Some("WAF-AUTOBAN"),
                    detail: format!("IP dang bi khoa tam thoi (con {remain}s)"),
                });
                return (
                    StatusCode::FORBIDDEN,
                    Json(json!({
                        "error": "403 Forbidden",
                        "reason": "IP temporarily banned due to repeated WAF violations",
                        "retry_after_secs": remain
                    })),
                )
                    .into_response();
            } else {
                // Hết hạn khóa -> đặt lại bộ đếm vi phạm
                entry.strikes = 0;
                entry.banned_until = None;
            }
        }
    }

    // Bước 2: Kiểm tra Token Bucket Rate Limiter theo (IP, path)
    let bucket_key = (client_ip, path_only.clone());
    let allowed = {
        let mut entry = state
            .buckets
            .entry(bucket_key)
            .or_insert_with(TokenBucket::new);
        entry.allow()
    };

    if !allowed {
        state.stats.rate_limited.fetch_add(1, Ordering::Relaxed);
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

    // Bước 3: [M] Tách parts & đọc Request Body (tối đa 64 KB) để quét cả payload POST/PUT
    let (parts, body) = req.into_parts();
    let body_bytes = match to_bytes(body, MAX_INSPECT_BODY_BYTES).await {
        Ok(b) => b,
        Err(_) => {
            return (
                StatusCode::PAYLOAD_TOO_LARGE,
                Json(json!({ "error": "413 Payload Too Large", "limit_bytes": MAX_INSPECT_BODY_BYTES })),
            )
                .into_response();
        }
    };

    let decoded_uri = url_decode_lossy(&raw_uri);
    let decoded_body = url_decode_lossy(&String::from_utf8_lossy(&body_bytes));
    let ua = parts
        .headers
        .get(header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let inspect_target = format!("{decoded_uri}\n{ua}\n{decoded_body}");

    for rule in &state.rules {
        if rule.regex.is_match(&inspect_target) {
            state.stats.blocked_waf.fetch_add(1, Ordering::Relaxed);
            let (strikes, just_banned) = record_waf_strike(&state, client_ip);
            let detail = if just_banned {
                format!(
                    "Phat hien {} (lan thu {strikes} -> AUTO-BAN {}s!)",
                    rule.category,
                    BAN_DURATION.as_secs()
                )
            } else {
                format!("Phat hien {} (vi pham {strikes}/{BAN_STRIKE_THRESHOLD})", rule.category)
            };

            write_waf_log(&WafEventLog {
                timestamp_sec: now_unix_secs(),
                client_ip: client_ip.to_string(),
                method,
                path: raw_uri,
                action: "BLOCK_WAF",
                rule_id: Some(rule.id),
                detail,
            });
            return (
                StatusCode::FORBIDDEN,
                Json(json!({
                    "error": "403 Forbidden",
                    "blocked_by": "mini-waf-ratelimiter",
                    "rule_id": rule.id,
                    "category": rule.category,
                    "strikes": strikes,
                    "banned": just_banned
                })),
            )
                .into_response();
        }
    }

    // Bước 4: Hợp lệ -> tái tạo lại Request với body nguyên vẹn và chuyển tiếp xuống Proxy
    state.stats.allowed.fetch_add(1, Ordering::Relaxed);
    write_waf_log(&WafEventLog {
        timestamp_sec: now_unix_secs(),
        client_ip: client_ip.to_string(),
        method,
        path: raw_uri,
        action: "ALLOW",
        rule_id: None,
        detail: format!("Forwarded to backend (body={} B)", body_bytes.len()),
    });

    let rebuilt_req = Request::from_parts(parts, Body::from(body_bytes));
    next.run(rebuilt_req).await
}

// =========================================================================
// 3. [M] ENDPOINT THỐNG KÊ /_waf/stats & REVERSE PROXY HANDLER (KÈM BODY)
// =========================================================================
async fn waf_stats_handler(State(state): State<Arc<WafState>>) -> impl IntoResponse {
    let now = Instant::now();
    let banned_ips: Vec<_> = state
        .strikes
        .iter()
        .filter_map(|entry| {
            let until = entry.banned_until?;
            if now < until {
                Some(json!({
                    "ip": entry.key().to_string(),
                    "strikes": entry.strikes,
                    "remaining_secs": until.duration_since(now).as_secs()
                }))
            } else {
                None
            }
        })
        .collect();

    Json(json!({
        "allowed": state.stats.allowed.load(Ordering::Relaxed),
        "blocked_waf": state.stats.blocked_waf.load(Ordering::Relaxed),
        "rate_limited": state.stats.rate_limited.load(Ordering::Relaxed),
        "blocked_banned": state.stats.blocked_banned.load(Ordering::Relaxed),
        "active_bans": banned_ips
    }))
}

async fn proxy_handler(State(state): State<Arc<WafState>>, req: Request) -> Response {
    let method = req.method().as_str().to_string();
    let path_and_query = req
        .uri()
        .path_and_query()
        .map(|pq| pq.as_str().to_string())
        .unwrap_or_else(|| "/".to_string());
    let content_type = req
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("text/plain")
        .to_string();

    let body_bytes = to_bytes(req.into_body(), MAX_INSPECT_BODY_BYTES)
        .await
        .unwrap_or_default();

    let Ok(mut backend) = TcpStream::connect(state.backend_addr).await else {
        return (
            StatusCode::BAD_GATEWAY,
            Json(json!({ "error": "502 Bad Gateway", "detail": "Backend offline" })),
        )
            .into_response();
    };

    let head = format!(
        "{method} {path_and_query} HTTP/1.1\r\nHost: localhost\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nX-Forwarded-By: mini-waf\r\nConnection: close\r\n\r\n",
        body_bytes.len()
    );
    if backend.write_all(head.as_bytes()).await.is_err()
        || backend.write_all(&body_bytes).await.is_err()
    {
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
// 4. BACKEND AXUM NỘI BỘ (127.0.0.1:18089 - HỖ TRỢ CẢ POST /api/login)
// =========================================================================
async fn backend_post_echo(body: String) -> String {
    format!("[BACKEND OK] Da nhan POST payload hop le ({} B): {body}\n", body.len())
}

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
        .route("/api/login", post(backend_post_echo))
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
        strikes: DashMap::new(),
        stats: WafStats::default(),
    });

    let app = Router::new()
        .route("/_waf/stats", get(waf_stats_handler))
        .fallback(proxy_handler)
        .layer(middleware::from_fn_with_state(
            Arc::clone(&state),
            waf_middleware,
        ))
        .with_state(state);

    let listener = TcpListener::bind(listen_addr).await?;
    println!("[WAF PROXY v2] Dang lang nghe tai http://{listen_addr} -> backend http://{backend_addr}");
    println!("  Body Inspection: <= 64KB | Auto-Ban: {BAN_STRIKE_THRESHOLD} strikes -> {}s | Stats: /_waf/stats\n", BAN_DURATION.as_secs());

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
            println!("mini-waf-ratelimiter v2 - WAF (URI + Body) + Token Bucket + Auto-Ban + Stats");
            println!("Cach dung:");
            println!("  1) Chay Backend   : cargo run -- backend");
            println!("  2) Chay WAF Proxy : cargo run -- waf");
        }
    }
    Ok(())
}

// 2. Chạy và kiểm chứng trên PowerShell
// Terminal 1: cargo run -- backend
// Terminal 2: cargo run -- waf
// Terminal 3 (Test quét POST Body, Auto-Ban sau 3 lần vi phạm & xem /_waf/stats):
// # 1. Gửi POST JSON sạch -> 200 OK
// curl.exe -i -X POST "http://127.0.0.1:18088/api/login" -H "Content-Type: application/json" -d '{"user":"phong","pass":"ok"}'

// # 2. Gửi 3 lần POST chứa SQLi / XSS / CMDi trong body -> lần thứ 3 kích hoạt AUTO-BAN 60s!
// curl.exe -i -X POST "http://127.0.0.1:18088/api/login" -H "Content-Type: application/json" -d '{"user":"admin'\''--"}'
// curl.exe -i -X POST "http://127.0.0.1:18088/api/login" -H "Content-Type: application/json" -d '{"bio":"<script>alert(1)</script>"}'
// curl.exe -i -X POST "http://127.0.0.1:18088/api/login" -H "Content-Type: application/json" -d '{"cmd":"; whoami"}'

// # 3. Gọi lại trang chủ sạch -> vẫn bị chặn 403 vì IP đang bị Auto-Ban!
// curl.exe -i "http://127.0.0.1:18088/"

// # 4. Xem thống kê thời gian thực & danh sách IP đang bị khóa
// curl.exe -s "http://127.0.0.1:18088/_waf/stats"

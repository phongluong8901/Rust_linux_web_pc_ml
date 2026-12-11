// Hybrid Engine chạy rất mượt: 4 luồng HTTP + 2 tab Headless Chrome hoàn tất toàn bộ 6 target chỉ trong 1.66s.

// Sang Bước 4 (Bước cuối của cdp-scraper): Retry tự động (Exponential Backoff) + Xuất kết quả chuẩn JSONL (scraped.jsonl).
// Điểm mới ở Bước 4:
// Auto-Retry với Exponential Backoff (scrape_with_retry): Khi gặp lỗi mạng/timeout/CDP, task tự thử lại tối đa MAX_RETRIES = 2 lần với độ trễ tăng dần (200ms → 400ms), đồng thời tự đổi proxy/User-Agent ở lần thử sau.

// Async JSONL Pipeline (scraped.jsonl): Dùng serde_json kết hợp tokio::fs::OpenOptions để ghi kết quả nối đuôi bất đồng bộ ngay khi từng target hoàn tất (không giữ toàn bộ dữ liệu trên RAM).

use chromiumoxide::browser::{Browser, BrowserConfig};
use futures::StreamExt;
use reqwest::header::USER_AGENT;
use reqwest::{Client, Proxy};
use serde::Serialize;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::fs::OpenOptions;
use tokio::io::AsyncWriteExt;
use tokio::sync::{mpsc, Mutex, Semaphore};
use tokio::time::{interval, MissedTickBehavior};

const OUTPUT_FILE: &str = "scraped.jsonl";
const MAX_RETRIES: u8 = 2;

const USER_AGENTS: &[&str] = &[
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 Chrome/131.0.0.0 Safari/537.36",
    "Mozilla/5.0 (Macintosh; Intel Mac OS X 14_7) AppleWebKit/605.1.15 Safari/605.1.15",
    "Mozilla/5.0 (X11; Linux x86_64; rv:133.0) Gecko/20100101 Firefox/133.0",
];

// =========================================================================
// KHỐI 1: PROXY POOL XOAY VÒNG LOCK-FREE
// =========================================================================
struct ProxyPool {
    clients: Vec<(String, Client)>,
    cursor: AtomicUsize,
}

impl ProxyPool {
    fn new(proxy_urls: &[&str], max_idle: usize) -> Result<Self, Box<dyn std::error::Error>> {
        let mut clients = Vec::new();

        if proxy_urls.is_empty() {
            let direct = Client::builder()
                .timeout(Duration::from_secs(6))
                .pool_max_idle_per_host(max_idle)
                .build()?;
            clients.push(("DIRECT".to_string(), direct));
        } else {
            for &p_url in proxy_urls {
                let c = Client::builder()
                    .timeout(Duration::from_secs(6))
                    .pool_max_idle_per_host(max_idle)
                    .proxy(Proxy::all(p_url)?)
                    .build()?;
                clients.push((p_url.to_string(), c));
            }
        }

        Ok(Self {
            clients,
            cursor: AtomicUsize::new(0),
        })
    }

    fn next_client(&self) -> (&str, Client) {
        let idx = self.cursor.fetch_add(1, Ordering::Relaxed) % self.clients.len();
        let (label, client) = &self.clients[idx];
        (label.as_str(), client.clone())
    }
}

// =========================================================================
// KHỐI 2: CẤU TRÚC TARGET, KẾT QUẢ JSONL & ASYNC WRITER
// =========================================================================
#[derive(Clone)]
struct ScrapeTarget {
    url: String,
    force_cdp: bool,
}

#[derive(Debug, Serialize)]
struct ScrapeRecord {
    ts: u64,
    url: String,
    engine: &'static str,
    via: String,
    ok: bool,
    attempts: u8,
    info: String,
    elapsed_ms: u128,
}

async fn run_jsonl_writer(mut rx: mpsc::Receiver<ScrapeRecord>) -> usize {
    let Ok(mut file) = OpenOptions::new()
        .create(true)
        .append(true)
        .open(OUTPUT_FILE)
        .await
    else {
        eprintln!("[Writer] Khong mo duoc file {}", OUTPUT_FILE);
        return 0;
    };

    let mut written = 0usize;
    while let Some(rec) = rx.recv().await {
        if let Ok(mut line) = serde_json::to_string(&rec) {
            line.push('\n');
            if file.write_all(line.as_bytes()).await.is_ok() {
                written += 1;
            }
        }
    }
    let _ = file.flush().await;
    written
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn needs_js_fallback(status: u16, body: &str) -> bool {
    if status == 403 || status == 503 {
        return true;
    }
    body.contains("<div id=\"root\"></div>") || body.contains("<div id=\"__next\"></div>")
}

// =========================================================================
// KHỐI 3: HYBRID ENGINE + RETRY EXPONENTIAL BACKOFF
// =========================================================================
async fn scrape_via_cdp(
    url: &str,
    browser: &Browser,
    cdp_sem: &Semaphore,
) -> Result<(&'static str, String, String), String> {
    let _tab_permit = cdp_sem
        .acquire()
        .await
        .map_err(|e| format!("CDP semaphore loi: {}", e))?;

    let page = browser
        .new_page(url)
        .await
        .map_err(|e| format!("CDP new_page loi: {}", e))?;

    let title = page
        .get_title()
        .await
        .map_err(|e| format!("CDP get_title loi: {}", e))?
        .unwrap_or_else(|| "(no title)".to_string());

    let text_len: usize = page
        .evaluate("document.body ? document.body.innerText.length : 0")
        .await
        .map_err(|e| format!("CDP eval loi: {}", e))?
        .into_value()
        .unwrap_or(0);

    let _ = page.close().await;

    Ok((
        "CDP",
        "Headless-Chrome".to_string(),
        format!("title='{}' | visible_chars={}", title, text_len),
    ))
}

async fn scrape_once(
    idx: usize,
    target: &ScrapeTarget,
    proxy_pool: &ProxyPool,
    http_sem: &Semaphore,
    rate_limiter: &Mutex<tokio::time::Interval>,
    browser: &Browser,
    cdp_sem: &Semaphore,
) -> Result<(&'static str, String, String), String> {
    if target.force_cdp {
        return scrape_via_cdp(&target.url, browser, cdp_sem).await;
    }

    let _permit = http_sem
        .acquire()
        .await
        .map_err(|e| format!("HTTP semaphore loi: {}", e))?;

    {
        let mut limiter = rate_limiter.lock().await;
        limiter.tick().await;
    }

    let (via, client) = proxy_pool.next_client();
    let ua = USER_AGENTS[idx % USER_AGENTS.len()];

    let resp = client
        .get(&target.url)
        .header(USER_AGENT, ua)
        .send()
        .await
        .map_err(|e| format!("HTTP loi: {}", e))?;

    let status = resp.status().as_u16();
    let body = resp
        .text()
        .await
        .map_err(|e| format!("HTTP body loi: {}", e))?;

    if needs_js_fallback(status, &body) {
        drop(_permit);
        return scrape_via_cdp(&target.url, browser, cdp_sem).await;
    }

    Ok((
        "HTTP",
        via.to_string(),
        format!("status={} | bytes={}", status, body.len()),
    ))
}

async fn scrape_with_retry(
    idx: usize,
    target: ScrapeTarget,
    proxy_pool: Arc<ProxyPool>,
    http_sem: Arc<Semaphore>,
    rate_limiter: Arc<Mutex<tokio::time::Interval>>,
    browser: Arc<Browser>,
    cdp_sem: Arc<Semaphore>,
) -> ScrapeRecord {
    let t0 = Instant::now();
    let mut last_err = String::new();

    for attempt in 1..=(MAX_RETRIES + 1) {
        match scrape_once(
            idx + attempt as usize,
            &target,
            &proxy_pool,
            &http_sem,
            &rate_limiter,
            &browser,
            &cdp_sem,
        )
        .await
        {
            Ok((engine, via, info)) => {
                return ScrapeRecord {
                    ts: now_unix(),
                    url: target.url,
                    engine,
                    via,
                    ok: true,
                    attempts: attempt,
                    info,
                    elapsed_ms: t0.elapsed().as_millis(),
                };
            }
            Err(e) => {
                last_err = e;
                if attempt <= MAX_RETRIES {
                    let backoff_ms = 200u64 * (1u64 << (attempt - 1));
                    println!(
                        "  [Retry {}/{}] {} -> cho {}ms (loi: {})",
                        attempt, MAX_RETRIES, target.url, backoff_ms, last_err
                    );
                    tokio::time::sleep(Duration::from_millis(backoff_ms)).await;
                }
            }
        }
    }

    ScrapeRecord {
        ts: now_unix(),
        url: target.url,
        engine: if target.force_cdp { "CDP" } else { "HTTP" },
        via: "FAILED".to_string(),
        ok: false,
        attempts: MAX_RETRIES + 1,
        info: last_err,
        elapsed_ms: t0.elapsed().as_millis(),
    }
}

// =========================================================================
// KHỐI 4: MAIN
// =========================================================================
#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    const MAX_HTTP_CONCURRENCY: usize = 4;
    const MAX_CDP_TABS: usize = 2;
    const RATE_INTERVAL_MS: u64 = 200;

    let start = Instant::now();
    let proxy_pool = Arc::new(ProxyPool::new(&[], MAX_HTTP_CONCURRENCY)?);

    let config = BrowserConfig::builder()
        .window_size(1280, 800)
        .build()
        .map_err(|e| format!("Loi BrowserConfig: {}", e))?;

    let (browser, mut handler) = Browser::launch(config).await?;
    let handler_task = tokio::spawn(async move {
        while let Some(ev) = handler.next().await {
            if ev.is_err() {
                break;
            }
        }
    });
    let browser = Arc::new(browser);

    let (writer_tx, writer_rx) = mpsc::channel::<ScrapeRecord>(64);
    let writer_handle = tokio::spawn(run_jsonl_writer(writer_rx));

    let targets = vec![
        ScrapeTarget { url: "https://jsonplaceholder.typicode.com/todos/1".into(), force_cdp: false },
        ScrapeTarget { url: "https://jsonplaceholder.typicode.com/todos/2".into(), force_cdp: false },
        ScrapeTarget { url: "https://example.com".into(), force_cdp: true },
        ScrapeTarget { url: "https://non-existent-domain-test-12345.invalid".into(), force_cdp: false },
        ScrapeTarget { url: "https://iana.org/help/example-domains".into(), force_cdp: true },
    ];

    let http_sem = Arc::new(Semaphore::new(MAX_HTTP_CONCURRENCY));
    let cdp_sem = Arc::new(Semaphore::new(MAX_CDP_TABS));

    let mut ticker = interval(Duration::from_millis(RATE_INTERVAL_MS));
    ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let rate_limiter = Arc::new(Mutex::new(ticker));

    println!(
        "[cdp-scraper] Hybrid Engine + Retry({}) + JSONL ({})\n",
        MAX_RETRIES, OUTPUT_FILE
    );

    let mut handles = Vec::with_capacity(targets.len());
    for (idx, target) in targets.into_iter().enumerate() {
        let tx = writer_tx.clone();
        let proxy_pool_c = Arc::clone(&proxy_pool);
        let http_sem_c = Arc::clone(&http_sem);
        let rate_limiter_c = Arc::clone(&rate_limiter);
        let browser_c = Arc::clone(&browser);
        let cdp_sem_c = Arc::clone(&cdp_sem);

        handles.push(tokio::spawn(async move {
            let rec = scrape_with_retry(
                idx,
                target,
                proxy_pool_c,
                http_sem_c,
                rate_limiter_c,
                browser_c,
                cdp_sem_c,
            )
            .await;

            let tag = if rec.ok { "OK " } else { "ERR" };
            println!(
                "  [{} | {:<4} | try={}] {} -> {} ({}ms)",
                tag, rec.engine, rec.attempts, rec.url, rec.info, rec.elapsed_ms
            );
            let _ = tx.send(rec).await;
        }));
    }

    drop(writer_tx);

    for h in handles {
        let _ = h.await;
    }

    let written = writer_handle.await?;

    if let Ok(mut b) = Arc::try_unwrap(browser) {
        let _ = b.close().await;
    }
    let _ = handler_task.await;

    println!(
        "\n[cdp-scraper] Xong trong {:.2}s | Da ghi {} dong vao '{}'",
        start.elapsed().as_secs_f64(),
        written,
        OUTPUT_FILE
    );
    Ok(())
}

// 3. Chạy thử Bước 4 & xem file JSONL:
// PowerShell


// cargo run
// Get-Content .\scraped.jsonl
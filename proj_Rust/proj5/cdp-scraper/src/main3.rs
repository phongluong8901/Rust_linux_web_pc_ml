// Sang Bước 3 của cdp-scraper: Hybrid Engine (HTTP Pool + Fallback sang Headless Chrome CDP) & Tự xoay Proxy Pool.

// Cơ chế mới ở Bước 3:
// Proxy Pool (ProxyPool): Khởi tạo sẵn mỗi proxy một reqwest::Client riêng (nếu không cấu hình proxy thì chạy Direct), xoay vòng bằng AtomicUsize (lock-free round-robin).

// Hybrid Routing (Fast HTTP → CDP Fallback):

// Mọi URL đi qua Fast HTTP Pool trước (tốn vài KB RAM).

// Nếu gặp trang bị chặn (403/503), nội dung rỗng/SPA (<div id="root"></div>, <div id="__next">), hoặc được gắn cờ force_cdp = true, hệ thống tự động đẩy sang Headless Chrome CDP (giới hạn tối đa 2 tab song song bằng cdp_sem) để render JS và lấy DOM thật.

use chromiumoxide::browser::{Browser, BrowserConfig};
use futures::StreamExt;
use reqwest::header::USER_AGENT;
use reqwest::{Client, Proxy};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{Mutex, Semaphore};
use tokio::time::{interval, MissedTickBehavior};

const USER_AGENTS: &[&str] = &[
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 Chrome/131.0.0.0 Safari/537.36",
    "Mozilla/5.0 (Macintosh; Intel Mac OS X 14_7) AppleWebKit/605.1.15 Safari/605.1.15",
    "Mozilla/5.0 (X11; Linux x86_64; rv:133.0) Gecko/20100101 Firefox/133.0",
];

// =========================================================================
// KHỐI 1 [MỚI]: PROXY POOL XOAY VÒNG LOCK-FREE (ROUND-ROBIN)
// =========================================================================
struct ProxyPool {
    clients: Vec<(String, Client)>, // (nhãn proxy, reqwest Client)
    cursor: AtomicUsize,
}

impl ProxyPool {
    fn new(proxy_urls: &[&str], max_idle: usize) -> Result<Self, Box<dyn std::error::Error>> {
        let mut clients = Vec::new();

        if proxy_urls.is_empty() {
            let direct = Client::builder()
                .timeout(Duration::from_secs(10))
                .pool_max_idle_per_host(max_idle)
                .build()?;
            clients.push(("DIRECT".to_string(), direct));
        } else {
            for &p_url in proxy_urls {
                let c = Client::builder()
                    .timeout(Duration::from_secs(10))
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
// KHỐI 2 [MỚI]: HYBRID SCRAPER (FAST HTTP -> FALLBACK HEADLESS CHROME CDP)
// =========================================================================
struct ScrapeTarget {
    url: String,
    force_cdp: bool, // Cờ ép dùng CDP nếu biết trước là trang SPA nặng JS
}

struct ScrapeResult {
    url: String,
    engine: &'static str, // "HTTP" hoặc "CDP"
    via: String,
    info: String,
    elapsed_ms: u128,
}

// Kiểm tra nhanh xem HTML tĩnh có phải vỏ SPA trống cần Chrome render JS không
fn needs_js_fallback(status: u16, body: &str) -> bool {
    if status == 403 || status == 503 {
        return true;
    }
    body.contains("<div id=\"root\"></div>") || body.contains("<div id=\"__next\"></div>")
}

async fn scrape_via_cdp(
    url: &str,
    browser: &Browser,
    cdp_sem: &Semaphore,
    t0: Instant,
) -> Result<ScrapeResult, String> {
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

    Ok(ScrapeResult {
        url: url.to_string(),
        engine: "CDP",
        via: "Headless-Chrome".to_string(),
        info: format!("title='{}' | visible_chars={}", title, text_len),
        elapsed_ms: t0.elapsed().as_millis(),
    })
}

async fn scrape_hybrid(
    idx: usize,
    target: ScrapeTarget,
    proxy_pool: Arc<ProxyPool>,
    http_sem: Arc<Semaphore>,
    rate_limiter: Arc<Mutex<tokio::time::Interval>>,
    browser: Arc<Browser>,
    cdp_sem: Arc<Semaphore>,
) -> Result<ScrapeResult, String> {
    let t0 = Instant::now();

    // Nếu ép dùng CDP ngay từ đầu thì đi thẳng qua Chrome
    if target.force_cdp {
        return scrape_via_cdp(&target.url, &browser, &cdp_sem, t0).await;
    }

    // 1. Thử Fast HTTP trước (qua Semaphore + Rate Limiter + Proxy Pool)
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
        .map_err(|e| format!("HTTP loi {}: {}", target.url, e))?;

    let status = resp.status().as_u16();
    let body = resp
        .text()
        .await
        .map_err(|e| format!("HTTP body loi {}: {}", target.url, e))?;

    // 2. Nếu phát hiện bị chặn hoặc trang SPA rỗng -> tự động Fallback sang CDP
    if needs_js_fallback(status, &body) {
        drop(_permit); // Trả slot HTTP trước khi sang CDP
        return scrape_via_cdp(&target.url, &browser, &cdp_sem, t0).await;
    }

    Ok(ScrapeResult {
        url: target.url,
        engine: "HTTP",
        via: via.to_string(),
        info: format!("status={} | bytes={}", status, body.len()),
        elapsed_ms: t0.elapsed().as_millis(),
    })
}

// =========================================================================
// KHỐI 3: MAIN — CHẠY HYBRID ENGINE (HTTP POOL + HEADLESS CHROME CDP)
// =========================================================================
#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    const MAX_HTTP_CONCURRENCY: usize = 4;
    const MAX_CDP_TABS: usize = 2;
    const RATE_INTERVAL_MS: u64 = 200;

    let start = Instant::now();

    // Để trống để chạy DIRECT; khi có proxy thật chỉ cần điền: &["http://ip1:port", "socks5://ip2:port"]
    let proxy_urls: &[&str] = &[];
    let proxy_pool = Arc::new(ProxyPool::new(proxy_urls, MAX_HTTP_CONCURRENCY)?);

    // Khởi chạy 1 phiên Headless Chrome dùng chung cho các tác vụ cần render JS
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

    // Trộn lẫn API tĩnh (chạy HTTP nhanh) và trang web cần render DOM (chạy CDP)
    let targets = vec![
        ScrapeTarget { url: "https://jsonplaceholder.typicode.com/todos/1".into(), force_cdp: false },
        ScrapeTarget { url: "https://jsonplaceholder.typicode.com/todos/2".into(), force_cdp: false },
        ScrapeTarget { url: "https://example.com".into(), force_cdp: true },
        ScrapeTarget { url: "https://jsonplaceholder.typicode.com/todos/3".into(), force_cdp: false },
        ScrapeTarget { url: "https://jsonplaceholder.typicode.com/todos/4".into(), force_cdp: false },
        ScrapeTarget { url: "https://iana.org/help/example-domains".into(), force_cdp: true },
    ];

    let http_sem = Arc::new(Semaphore::new(MAX_HTTP_CONCURRENCY));
    let cdp_sem = Arc::new(Semaphore::new(MAX_CDP_TABS));

    let mut ticker = interval(Duration::from_millis(RATE_INTERVAL_MS));
    ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let rate_limiter = Arc::new(Mutex::new(ticker));

    println!(
        "[cdp-scraper] Hybrid Engine: {} targets | HTTP={} | CDP_Tabs={}\n",
        targets.len(),
        MAX_HTTP_CONCURRENCY,
        MAX_CDP_TABS
    );

    let mut handles = Vec::with_capacity(targets.len());
    for (idx, target) in targets.into_iter().enumerate() {
        handles.push(tokio::spawn(scrape_hybrid(
            idx,
            target,
            Arc::clone(&proxy_pool),
            Arc::clone(&http_sem),
            Arc::clone(&rate_limiter),
            Arc::clone(&browser),
            Arc::clone(&cdp_sem),
        )));
    }

    for h in handles {
        match h.await? {
            Ok(res) => println!(
                "  [{:<4} | {:<15}] {} -> {} ({}ms)",
                res.engine, res.via, res.url, res.info, res.elapsed_ms
            ),
            Err(e) => eprintln!("  [ERR] {}", e),
        }
    }

    // Đóng trình duyệt sạch sẽ sau khi tất cả task hoàn tất
    if let Ok(mut b) = Arc::try_unwrap(browser) {
        let _ = b.close().await;
    }
    let _ = handler_task.await;

    println!(
        "\n[cdp-scraper] Hoan tat Hybrid Scrape trong {:.2}s!",
        start.elapsed().as_secs_f64()
    );
    Ok(())
}
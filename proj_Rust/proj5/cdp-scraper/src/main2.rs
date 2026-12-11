// Sang Bước 2 của cdp-scraper: Pool HTTP song song (reqwest) + Giới hạn đồng thời (Semaphore) + Rate Limiter (Token Bucket)

// Trong thực tế, mở tab Chrome cho mọi URL rất tốn RAM/CPU. Bước này ta dựng tầng Fast HTTP Pool để cào nhanh hàng loạt trang tĩnh/API với tốc độ kiểm soát:

// reqwest::Client (Connection Pooling): Dùng chung 1 Client cho toàn bộ task để tái sử dụng kết nối TCP/TLS (Keep-Alive).

// tokio::sync::Semaphore: Giới hạn tối đa MAX_CONCURRENCY = 4 request chạy song song cùng lúc.

// Rate Limiter (tokio::time::interval): Khống chế nhịp gửi tối đa 4 req/giây (250ms/lượt) để tránh bị server đích chặn IP (429 Too Many Requests), kèm xoay vòng User-Agent.

use reqwest::header::USER_AGENT;
use reqwest::Client;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{Mutex, Semaphore};
use tokio::time::{interval, MissedTickBehavior};

// [MỚI] Danh sách User-Agent để xoay vòng cho từng request
const USER_AGENTS: &[&str] = &[
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 Chrome/131.0.0.0 Safari/537.36",
    "Mozilla/5.0 (Macintosh; Intel Mac OS X 14_7) AppleWebKit/605.1.15 Safari/605.1.15",
    "Mozilla/5.0 (X11; Linux x86_64; rv:133.0) Gecko/20100101 Firefox/133.0",
];

// [MỚI] Kết quả trích xuất gọn từ mỗi request
struct FetchResult {
    url: String,
    status: u16,
    bytes: usize,
    elapsed_ms: u128,
}

// [MỚI] Hàm tải 1 URL đi qua Semaphore (giới hạn luồng) + Rate Limiter (giới hạn tốc độ)
async fn fetch_url(
    idx: usize,
    url: String,
    client: Client,
    sem: Arc<Semaphore>,
    rate_limiter: Arc<Mutex<tokio::time::Interval>>,
) -> Result<FetchResult, String> {
    // 1. Xin permit từ Semaphore để không vượt quá số kết nối đồng thời
    let _permit = sem
        .acquire()
        .await
        .map_err(|e| format!("Semaphore loi: {}", e))?;

    // 2. Chờ nhịp Rate Limiter (Token Bucket đơn giản: mỗi tick nhả 1 lượt gửi)
    {
        let mut limiter = rate_limiter.lock().await;
        limiter.tick().await;
    }

    let ua = USER_AGENTS[idx % USER_AGENTS.len()];
    let t0 = Instant::now();

    // 3. Gửi HTTP GET qua connection pool của `reqwest::Client`
    let resp = client
        .get(&url)
        .header(USER_AGENT, ua)
        .send()
        .await
        .map_err(|e| format!("Loi mang {}: {}", url, e))?;

    let status = resp.status().as_u16();
    let body = resp
        .text()
        .await
        .map_err(|e| format!("Loi doc body {}: {}", url, e))?;

    Ok(FetchResult {
        url,
        status,
        bytes: body.len(),
        elapsed_ms: t0.elapsed().as_millis(),
    })
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    const MAX_CONCURRENCY: usize = 4; // Tối đa 4 request chạy song song
    const RATE_INTERVAL_MS: u64 = 250; // Tối đa 4 req/giây (1000ms / 250ms)

    let start = Instant::now();

    // Tạo danh sách 12 URL mẫu để test pool tốc độ cao
    let urls: Vec<String> = (1..=12)
        .map(|i| format!("https://jsonplaceholder.typicode.com/todos/{}", i))
        .collect();

    // Khởi tạo 1 `Client` dùng chung (tự động giữ connection pool Keep-Alive)
    let client = Client::builder()
        .timeout(Duration::from_secs(10))
        .pool_max_idle_per_host(MAX_CONCURRENCY)
        .build()?;

    let sem = Arc::new(Semaphore::new(MAX_CONCURRENCY));

    let mut ticker = interval(Duration::from_millis(RATE_INTERVAL_MS));
    ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let rate_limiter = Arc::new(Mutex::new(ticker));

    println!(
        "[cdp-scraper] HTTP Pool: {} URLs | Max Concurrency={} | Rate={}ms/req\n",
        urls.len(),
        MAX_CONCURRENCY,
        RATE_INTERVAL_MS
    );

    // Spawn toàn bộ task song song; Semaphore + Rate Limiter sẽ tự điều tiết lưu lượng
    let mut handles = Vec::with_capacity(urls.len());
    for (idx, url) in urls.into_iter().enumerate() {
        let client_c = client.clone();
        let sem_c = Arc::clone(&sem);
        let rl_c = Arc::clone(&rate_limiter);

        handles.push(tokio::spawn(async move {
            fetch_url(idx, url, client_c, sem_c, rl_c).await
        }));
    }

    let mut ok_count = 0usize;
    let mut total_bytes = 0usize;

    for h in handles {
        match h.await? {
            Ok(res) => {
                ok_count += 1;
                total_bytes += res.bytes;
                println!(
                    "  [OK {}] {} | {} bytes | {}ms",
                    res.status, res.url, res.bytes, res.elapsed_ms
                );
            }
            Err(e) => eprintln!("  [ERR] {}", e),
        }
    }

    println!(
        "\n[cdp-scraper] Hoan tat {}/12 URLs ({} bytes) trong {:.2}s!",
        ok_count,
        total_bytes,
        start.elapsed().as_secs_f64()
    );
    Ok(())
}
use reqwest::Client;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::Semaphore;

#[derive(Serialize)]
struct ChatCompletionRequest {
    model: String,
    messages: Vec<ChatMessage>,
    max_tokens: u32,
    stream: bool,
}

#[derive(Serialize)]
struct ChatMessage {
    role: String,
    content: String,
}

#[derive(Deserialize)]
struct StreamChunk {
    choices: Option<Vec<StreamChoice>>,
}

#[derive(Deserialize)]
struct StreamChoice {
    delta: Option<StreamDelta>,
}

#[derive(Deserialize)]
struct StreamDelta {
    content: Option<String>,
}

#[derive(Clone)]
struct RequestMetrics {
    ok: bool,
    ttft_ms: f64,
    tpot_ms: f64,
    total_ms: f64,
    tokens: usize,
}

#[derive(Serialize)]
struct BenchReport {
    endpoint: String,
    model: String,
    concurrency: usize,
    total_requests: usize,
    success_requests: usize,
    total_tokens: usize,
    throughput_tok_per_sec: f64,
    ttft_p50_ms: f64,
    ttft_p95_ms: f64,
    ttft_p99_ms: f64,
    tpot_p50_ms: f64,
    tpot_p95_ms: f64,
    tpot_p99_ms: f64,
}

fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let idx = ((sorted.len() - 1) as f64 * p).round() as usize;
    sorted[idx.min(sorted.len() - 1)]
}

async fn run_single_stream(
    client: &Client,
    endpoint: &str,
    model: &str,
    prompt: &str,
    max_tokens: u32,
) -> RequestMetrics {
    let t_start = Instant::now();
    let mut first_token_at: Option<Instant> = None;
    let mut last_token_at: Option<Instant> = None;
    let mut token_chunks = 0usize;
    let mut sse_buf = String::new();

    let payload = ChatCompletionRequest {
        model: model.to_string(),
        messages: vec![ChatMessage {
            role: "user".to_string(),
            content: prompt.to_string(),
        }],
        max_tokens,
        stream: true,
    };

    let resp = match client.post(endpoint).json(&payload).send().await {
        Ok(r) if r.status().is_success() => r,
        _ => {
            return RequestMetrics {
                ok: false,
                ttft_ms: 0.0,
                tpot_ms: 0.0,
                total_ms: t_start.elapsed().as_secs_f64() * 1000.0,
                tokens: 0,
            };
        }
    };

    let mut stream = resp;
    while let Ok(Some(chunk)) = stream.chunk().await {
        let now = Instant::now();
        sse_buf.push_str(&String::from_utf8_lossy(&chunk));

        while let Some(pos) = sse_buf.find('\n') {
            let line = sse_buf[..pos].trim().to_string();
            sse_buf.drain(..=pos);

            let Some(data) = line.strip_prefix("data:") else {
                continue;
            };
            let data = data.trim();
            if data == "[DONE]" {
                break;
            }

            if let Ok(parsed) = serde_json::from_str::<StreamChunk>(data) {
                let has_text = parsed
                    .choices
                    .as_ref()
                    .and_then(|c| c.first())
                    .and_then(|ch| ch.delta.as_ref())
                    .and_then(|d| d.content.as_ref())
                    .map(|s| !s.is_empty())
                    .unwrap_or(false);

                if has_text {
                    if first_token_at.is_none() {
                        first_token_at = Some(now);
                    }
                    last_token_at = Some(now);
                    token_chunks += 1;
                }
            }
        }
    }

    let total_ms = t_start.elapsed().as_secs_f64() * 1000.0;
    let ttft_ms = first_token_at
        .map(|t| t.duration_since(t_start).as_secs_f64() * 1000.0)
        .unwrap_or(total_ms);

    let tpot_ms = match (first_token_at, last_token_at) {
        (Some(f), Some(l)) if token_chunks > 1 => {
            (l.duration_since(f).as_secs_f64() * 1000.0) / (token_chunks - 1) as f64
        }
        _ => 0.0,
    };

    RequestMetrics {
        ok: true,
        ttft_ms,
        tpot_ms,
        total_ms,
        tokens: token_chunks.max(1),
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let endpoint = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "http://127.0.0.1:11434/v1/chat/completions".to_string());
    let model = std::env::args()
        .nth(2)
        .unwrap_or_else(|| "qwen2.5:1.5b".to_string());
    let total_requests: usize = std::env::args()
        .nth(3)
        .and_then(|s| s.parse().ok())
        .unwrap_or(16);
    let concurrency: usize = std::env::args()
        .nth(4)
        .and_then(|s| s.parse().ok())
        .unwrap_or(4);

    let client = Client::builder()
        .timeout(Duration::from_secs(60))
        .build()?;
    let sem = Arc::new(Semaphore::new(concurrency));

    println!("================ LLM-BENCH-PROFILER ================");
    println!("Endpoint: {endpoint} | Model: {model}");
    println!("Requests: {total_requests} | Concurrency: {concurrency}");

    let t_wall = Instant::now();
    let mut handles = Vec::with_capacity(total_requests);

    for i in 0..total_requests {
        let permit = Arc::clone(&sem).acquire_owned().await?;
        let client = client.clone();
        let ep = endpoint.clone();
        let mdl = model.clone();
        let prompt = format!("Giải thích ngắn gọn ý #{i} về kiến trúc KV-Cache trong LLM.");

        handles.push(tokio::spawn(async move {
            let _permit = permit;
            run_single_stream(&client, &ep, &mdl, &prompt, 64).await
        }));
    }

    let mut results = Vec::with_capacity(total_requests);
    for h in handles {
        results.push(h.await?);
    }
    let wall_sec = t_wall.elapsed().as_secs_f64().max(1e-6);

    let ok_results: Vec<&RequestMetrics> = results.iter().filter(|r| r.ok).collect();
    let total_tokens: usize = ok_results.iter().map(|r| r.tokens).sum();

    let mut ttfts: Vec<f64> = ok_results.iter().map(|r| r.ttft_ms).collect();
    let mut tpots: Vec<f64> = ok_results.iter().map(|r| r.tpot_ms).collect();
    ttfts.sort_by(|a, b| a.total_cmp(b));
    tpots.sort_by(|a, b| a.total_cmp(b));

    let report = BenchReport {
        endpoint,
        model,
        concurrency,
        total_requests,
        success_requests: ok_results.len(),
        total_tokens,
        throughput_tok_per_sec: total_tokens as f64 / wall_sec,
        ttft_p50_ms: percentile(&ttfts, 0.50),
        ttft_p95_ms: percentile(&ttfts, 0.95),
        ttft_p99_ms: percentile(&ttfts, 0.99),
        tpot_p50_ms: percentile(&tpots, 0.50),
        tpot_p95_ms: percentile(&tpots, 0.95),
        tpot_p99_ms: percentile(&tpots, 0.99),
    };

    println!("\n[SUMMARY]");
    println!(
        "  Success: {}/{} | Tokens: {} | Throughput: {:.2} tok/s",
        report.success_requests, report.total_requests, report.total_tokens, report.throughput_tok_per_sec
    );
    println!(
        "  TTFT (ms)  -> p50: {:.1} | p95: {:.1} | p99: {:.1}",
        report.ttft_p50_ms, report.ttft_p95_ms, report.ttft_p99_ms
    );
    println!(
        "  TPOT (ms)  -> p50: {:.1} | p95: {:.1} | p99: {:.1}",
        report.tpot_p50_ms, report.tpot_p95_ms, report.tpot_p99_ms
    );

    let json_out = serde_json::to_string_pretty(&report)?;
    std::fs::write("bench_report.json", &json_out)?;
    println!("[SAVED] bench_report.json");
    println!("====================================================");
    Ok(())
}

// 3. Chạy và kiểm chứng trên PowerShell
// # Đo trực tiếp với server OpenAI-compatible (vd Ollama đang mở ở 11434):
// cargo run --release -- "http://127.0.0.1:11434/v1/chat/completions" "qwen2.5:1.5b"

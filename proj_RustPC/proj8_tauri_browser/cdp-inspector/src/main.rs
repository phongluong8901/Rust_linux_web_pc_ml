// Sang Bước 3 (bước cuối của cdp-inspector): tự động hóa thu thập dữ liệu (scrape <url> <css_selector> [out.json]) — bật sự kiện vòng đời trang qua Page.enable, điều hướng tới URL, lắng nghe bất đồng bộ sự kiện Page.loadEventFired từ WebSocket của trình duyệt (kèm giới hạn timeout), sau đó truy vấn toàn bộ phần tử khớp bộ chọn CSS và xuất ra file JSON.

use base64::{engine::general_purpose::STANDARD, Engine as _};
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::{json, Value};
use std::env;
use std::fs;
use std::time::Duration; // [M] Định nghĩa thời gian timeout chờ tải trang và thời gian ổn định DOM
use tokio::net::TcpStream;
use tokio::time::{sleep, timeout}; // [M] Chờ bất đồng bộ sự kiện Page.loadEventFired có giới hạn thời gian
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{connect_async, MaybeTlsStream, WebSocketStream};

const CDP_HTTP_ENDPOINT: &str = "http://127.0.0.1:9222/json";

type CdpSocket = WebSocketStream<MaybeTlsStream<TcpStream>>;

#[derive(Deserialize, Debug)]
struct TargetInfo {
    id: String,
    title: String,
    url: String,
    #[serde(rename = "type")]
    target_type: String,
    #[serde(rename = "webSocketDebuggerUrl")]
    ws_url: Option<String>,
}

async fn fetch_open_pages() -> Result<Vec<TargetInfo>, Box<dyn std::error::Error>> {
    let targets: Vec<TargetInfo> = reqwest::get(CDP_HTTP_ENDPOINT)
        .await
        .map_err(|e| {
            format!("Khong ket noi duoc toi {CDP_HTTP_ENDPOINT} (hay mo Chrome/Edge voi --remote-debugging-port=9222): {e}")
        })?
        .json()
        .await?;

    let pages = targets
        .into_iter()
        .filter(|t| t.target_type == "page")
        .collect();

    Ok(pages)
}

async fn send_cdp_on_stream(
    ws_stream: &mut CdpSocket,
    req_id: u64,
    method: &str,
    params: Value,
) -> Result<Value, Box<dyn std::error::Error>> {
    let payload = json!({
        "id": req_id,
        "method": method,
        "params": params,
    });

    ws_stream
        .send(Message::Text(payload.to_string().into()))
        .await?;

    while let Some(frame) = ws_stream.next().await {
        let msg = frame?;
        if let Message::Text(text) = msg {
            let parsed: Value = serde_json::from_str(&text)?;
            if parsed.get("id").and_then(|v| v.as_u64()) == Some(req_id) {
                if let Some(err) = parsed.get("error") {
                    return Err(format!("Loi tu CDP ({method}): {err}").into());
                }
                return Ok(parsed);
            }
        }
    }

    Err("Ket noi WebSocket dong truoc khi nhan duoc phan hoi tu trinh duyet".into())
}

// [M] Đọc luồng sự kiện bất đồng bộ từ WebSocket cho tới khi trình duyệt phát đúng tên event cần đợi
async fn wait_for_cdp_event(
    ws_stream: &mut CdpSocket,
    event_name: &str,
    max_wait: Duration,
) -> Result<Value, Box<dyn std::error::Error>> {
    let wait_task = async {
        while let Some(frame) = ws_stream.next().await {
            let msg = frame?;
            if let Message::Text(text) = msg {
                let parsed: Value = serde_json::from_str(&text)?;
                if parsed.get("method").and_then(|v| v.as_str()) == Some(event_name) {
                    return Ok::<Value, Box<dyn std::error::Error>>(parsed);
                }
            }
        }
        Err("Ket noi WebSocket dong trong khi dang cho su kien trang tai xong".into())
    };

    timeout(max_wait, wait_task)
        .await
        .map_err(|_| format!("Het thoi gian cho su kien '{event_name}' ({}s)", max_wait.as_secs()))?
}

async fn send_cdp_command(
    ws_url: &str,
    req_id: u64,
    method: &str,
    params: Value,
) -> Result<Value, Box<dyn std::error::Error>> {
    let (mut ws_stream, _) = connect_async(ws_url).await?;
    send_cdp_on_stream(&mut ws_stream, req_id, method, params).await
}

async fn get_active_tab_ws() -> Result<(String, String), Box<dyn std::error::Error>> {
    let pages = fetch_open_pages().await?;
    let first_page = pages
        .into_iter()
        .find(|p| p.ws_url.is_some())
        .ok_or("Khong tim thay tab nao san sang (hoac tab dang bi DevTools khac mo)")?;

    let ws_url = first_page.ws_url.unwrap();
    Ok((first_page.title, ws_url))
}

async fn capture_screenshot(out_file: &str) -> Result<(), Box<dyn std::error::Error>> {
    let (title, ws_url) = get_active_tab_ws().await?;
    println!("[CDP] Dang chup anh tab '{title}'...");
    let (mut ws_stream, _) = connect_async(&ws_url).await?;

    let res = send_cdp_on_stream(
        &mut ws_stream,
        1,
        "Page.captureScreenshot",
        json!({ "format": "png" }),
    )
    .await?;

    let b64_data = res["result"]["data"]
        .as_str()
        .ok_or("CDP khong tra ve du lieu anh base64")?;
    let png_bytes = STANDARD.decode(b64_data)?;
    fs::write(out_file, &png_bytes)?;
    println!(
        "[OK] Da luu anh chup man hinh ({} bytes) -> {out_file}",
        png_bytes.len()
    );
    Ok(())
}

async fn dump_dom(out_file: &str) -> Result<(), Box<dyn std::error::Error>> {
    let (title, ws_url) = get_active_tab_ws().await?;
    println!("[CDP] Dang trich xuat DOM tu tab '{title}'...");
    let (mut ws_stream, _) = connect_async(&ws_url).await?;

    let doc_res = send_cdp_on_stream(
        &mut ws_stream,
        1,
        "DOM.getDocument",
        json!({ "depth": 0 }),
    )
    .await?;

    let node_id = doc_res["result"]["root"]["nodeId"]
        .as_i64()
        .ok_or("Khong lay duoc root nodeId tu DOM.getDocument")?;

    let html_res = send_cdp_on_stream(
        &mut ws_stream,
        2,
        "DOM.getOuterHTML",
        json!({ "nodeId": node_id }),
    )
    .await?;

    let outer_html = html_res["result"]["outerHTML"]
        .as_str()
        .ok_or("Khong lay duoc outerHTML tu DOM.getOuterHTML")?;

    fs::write(out_file, outer_html)?;
    let preview: String = outer_html.chars().take(240).collect();
    println!(
        "[OK] Da luu DOM HTML ({} bytes) -> {out_file}",
        outer_html.len()
    );
    println!("[PREVIEW] {preview}...");
    Ok(())
}

// [M] Quy trình tự động: Page.enable -> Page.navigate -> đợi Page.loadEventFired -> trích xuất CSS selector -> xuất JSON
async fn scrape_selector(
    url: &str,
    selector: &str,
    out_file: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let (title, ws_url) = get_active_tab_ws().await?;
    println!("[CDP] Mo phien scrape tren tab '{title}'...");
    let (mut ws_stream, _) = connect_async(&ws_url).await?;

    // [M] Bước 1: Bật Page domain để trình duyệt phát sự kiện loadEventFired qua WebSocket
    send_cdp_on_stream(&mut ws_stream, 1, "Page.enable", json!({})).await?;

    // [M] Bước 2: Điều hướng sang URL mục tiêu
    println!("[CDP] Dang tai trang: {url}");
    let nav_res = send_cdp_on_stream(
        &mut ws_stream,
        2,
        "Page.navigate",
        json!({ "url": url }),
    )
    .await?;

    if let Some(err_text) = nav_res["result"]["errorText"].as_str() {
        return Err(format!("Loi tai trang '{url}': {err_text}").into());
    }

    // [M] Bước 3: Chờ trình duyệt phát sự kiện Page.loadEventFired (tối đa 15 giây)
    wait_for_cdp_event(&mut ws_stream, "Page.loadEventFired", Duration::from_secs(15)).await?;
    sleep(Duration::from_millis(500)).await; // [M] Chờ thêm 500ms để script render DOM hoàn tất
    println!("[CDP] Trang da tai xong! Dang truy van selector: {selector}");

    // [M] Bước 4: Escape selector bằng serde_json để tránh lỗi cú pháp nếu selector chứa dấu nháy
    let selector_json = serde_json::to_string(selector)?;
    let js_code = format!(
        r#"(() => {{
            const nodes = Array.from(document.querySelectorAll({selector_json}));
            return nodes.map((el, idx) => ({{
                index: idx,
                tag: el.tagName.toLowerCase(),
                text: (el.innerText || el.textContent || "").trim(),
                href: el.getAttribute("href") || null
            }}));
        }})()"#
    );

    let eval_res = send_cdp_on_stream(
        &mut ws_stream,
        3,
        "Runtime.evaluate",
        json!({ "expression": js_code, "returnByValue": true }),
    )
    .await?;

    let items = eval_res["result"]["result"]["value"].clone();
    let count = items.as_array().map(|a| a.len()).unwrap_or(0);

    let report = json!({
        "url": url,
        "selector": selector,
        "count": count,
        "items": items,
    });

    fs::write(out_file, serde_json::to_string_pretty(&report)?)?;
    println!("[OK] Da trich xuat {count} phan tu -> {out_file}");

    if let Some(arr) = items.as_array() {
        for item in arr.iter().take(5) {
            println!("  - [{}] <{}> {}", item["index"], item["tag"], item["text"]);
        }
    }

    Ok(())
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = env::args().collect();

    match args.get(1).map(String::as_str) {
        None | Some("tabs") => {
            let pages = fetch_open_pages().await?;
            println!("Tim thay {} tab dang mo:\n", pages.len());
            for (idx, p) in pages.iter().enumerate() {
                println!("[{}] {}", idx + 1, p.title);
                println!("    URL : {}", p.url);
                println!("    ID  : {}", p.id);
                println!(
                    "    WS  : {}\n",
                    p.ws_url.as_deref().unwrap_or("(Dang bi khoa boi DevTools khac)")
                );
            }
        }
        Some("goto") => {
            let Some(url) = args.get(2) else {
                eprintln!("Cach dung: cargo run -- goto <url>");
                return Ok(());
            };
            let (title, ws_url) = get_active_tab_ws().await?;
            println!("[CDP] Dang dieu huong tab '{title}' -> {url}");
            let res = send_cdp_command(
                &ws_url,
                1,
                "Page.navigate",
                json!({ "url": url }),
            )
            .await?;
            println!("[OK] Ket qua dieu huong: {}", res["result"]);
        }
        Some("eval") => {
            let Some(expr) = args.get(2) else {
                eprintln!("Cach dung: cargo run -- eval \"<bieu_thuc_js>\"");
                return Ok(());
            };
            let (title, ws_url) = get_active_tab_ws().await?;
            println!("[CDP] Thuc thi JS tren tab '{title}': {expr}");
            let res = send_cdp_command(
                &ws_url,
                1,
                "Runtime.evaluate",
                json!({ "expression": expr, "returnByValue": true }),
            )
            .await?;
            println!("[RESULT] {}", res["result"]["result"]);
        }
        Some("screenshot") => {
            let out_file = args.get(2).map(String::as_str).unwrap_or("screenshot.png");
            capture_screenshot(out_file).await?;
        }
        Some("dom") => {
            let out_file = args.get(2).map(String::as_str).unwrap_or("dom.html");
            dump_dom(out_file).await?;
        }
        Some("scrape") => { // [M] Tự động tải URL, đợi loadEventFired và trích xuất phần tử theo CSS selector
            let (Some(url), Some(selector)) = (args.get(2), args.get(3)) else {
                eprintln!("Cach dung: cargo run -- scrape <url> <css_selector> [output.json]");
                return Ok(());
            };
            let out_file = args.get(4).map(String::as_str).unwrap_or("scrape_result.json");
            scrape_selector(url, selector, out_file).await?;
        }
        Some(other) => {
            eprintln!("Lenh khong hop le: '{other}'.");
            eprintln!("Cach dung:");
            eprintln!("  cargo run -- tabs");
            eprintln!("  cargo run -- goto <url>");
            eprintln!("  cargo run -- eval \"<js_expression>\"");
            eprintln!("  cargo run -- screenshot [output.png]");
            eprintln!("  cargo run -- dom [output.html]");
            eprintln!("  cargo run -- scrape <url> <css_selector> [output.json]"); // [M]
        }
    }

    Ok(())
}

// 2. Chạy và kiểm tra
// Đảm bảo cửa sổ Edge/Chrome đang mở với --remote-debugging-port=9222, sau đó chạy thử lệnh scrape:
// # 1. Cào toàn bộ liên kết <a> trên trang rust-lang.org và lưu thành rust_links.json
// cargo run -- scrape https://www.rust-lang.org "a[href]" rust_links.json

// # 2. Xem nội dung JSON đã trích xuất
// Get-Content rust_links.json | Select-Object -First 30

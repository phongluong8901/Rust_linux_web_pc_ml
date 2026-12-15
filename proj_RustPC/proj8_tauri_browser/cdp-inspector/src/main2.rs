// Sang Bước 2 của cdp-inspector: bổ sung tính năng chụp ảnh màn hình trang web lưu thành file PNG (screenshot [file.png] qua Page.captureScreenshot + giải mã base64) và trích xuất toàn bộ cây DOM HTML (dom [file.html] qua DOM.getDocument + DOM.getOuterHTML).

use base64::{engine::general_purpose::STANDARD, Engine as _}; // [M] Bộ giải mã base64 chuẩn để xuất file ảnh PNG
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::{json, Value};
use std::env;
use std::fs; // [M] Ghi file ảnh PNG và mã nguồn DOM HTML xuống ổ đĩa
use tokio::net::TcpStream; // [M] Kiểu socket TCP nền của kết nối WebSocket CDP
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{connect_async, MaybeTlsStream, WebSocketStream}; // [M] Giữ phiên WebSocket dùng chung cho nhiều lệnh CDP liên tiếp

const CDP_HTTP_ENDPOINT: &str = "http://127.0.0.1:9222/json";

type CdpSocket = WebSocketStream<MaybeTlsStream<TcpStream>>; // [M] Định danh gọn cho luồng WebSocket kết nối tới tab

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

// [M] Gửi lệnh CDP trên phiên WebSocket đang mở (giữ nguyên session/nodeId giữa các bước gọi)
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

async fn send_cdp_command(
    ws_url: &str,
    req_id: u64,
    method: &str,
    params: Value,
) -> Result<Value, Box<dyn std::error::Error>> {
    let (mut ws_stream, _) = connect_async(ws_url).await?;
    send_cdp_on_stream(&mut ws_stream, req_id, method, params).await // [M] Tái sử dụng hàm gửi trên stream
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

// [M] Chụp ảnh khung nhìn hiện tại của tab trình duyệt và lưu thành file PNG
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

// [M] Lấy root nodeId qua DOM.getDocument rồi trích xuất toàn bộ HTML qua DOM.getOuterHTML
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
        Some("screenshot") => { // [M] Chụp ảnh tab đang mở lưu ra file PNG
            let out_file = args.get(2).map(String::as_str).unwrap_or("screenshot.png");
            capture_screenshot(out_file).await?;
        }
        Some("dom") => { // [M] Trích xuất toàn bộ DOM HTML của trang hiện tại
            let out_file = args.get(2).map(String::as_str).unwrap_or("dom.html");
            dump_dom(out_file).await?;
        }
        Some(other) => {
            eprintln!("Lenh khong hop le: '{other}'.");
            eprintln!("Cach dung:");
            eprintln!("  cargo run -- tabs");
            eprintln!("  cargo run -- goto <url>");
            eprintln!("  cargo run -- eval \"<js_expression>\"");
            eprintln!("  cargo run -- screenshot [output.png]"); // [M]
            eprintln!("  cargo run -- dom [output.html]");       // [M]
        }
    }

    Ok(())
}

// 3. Chạy và kiểm tra
// # 1. Chụp ảnh màn hình tab đang mở và mở file PNG kiểm tra
// cargo run -- screenshot page.png
// Invoke-Item page.png

// # 2. Trích xuất toàn bộ cây DOM HTML của trang hiện tại ra file page.html
// cargo run -- dom page.html
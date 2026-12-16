// Sang Bước 3 (bước cuối của http1-from-scratch): hiện thực Chunked Transfer Encoding (Transfer-Encoding: chunked) theo chuẩn RFC 9112 để truyền dữ liệu dạng luồng (streaming) từng mảnh về Client mà không cần biết trước tổng kích thước Content-Length.

use std::collections::HashMap;
use std::env;
use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::{sleep, timeout}; // [M] Thêm sleep() để tạo độ trễ giữa các mảnh chunk khi truyền luồng

const KEEP_ALIVE_TIMEOUT_SECS: u64 = 10;
const STATIC_DIR: &str = "public";

#[derive(Debug)]
struct HttpRequest {
    method: String,
    path: String,
    version: String,
    headers: HashMap<String, String>,
}

fn ensure_sample_static_files() -> Result<(), Box<dyn Error>> {
    let dir = Path::new(STATIC_DIR);
    if !dir.exists() {
        fs::create_dir_all(dir)?;
        fs::write(
            dir.join("index.html"),
            "<!DOCTYPE html><html><head><link rel='stylesheet' href='/static/style.css'></head>\
             <body><h1>Static File Server (HTTP/1.1 Keep-Alive)</h1><p>Tai tu thu muc public/</p></body></html>",
        )?;
        fs::write(
            dir.join("style.css"),
            "body { font-family: sans-serif; background: #111; color: #0f0; padding: 2rem; }\n",
        )?;
        fs::write(
            dir.join("info.json"),
            "{\"server\": \"http1-from-scratch\", \"keep_alive\": true}\n",
        )?;
        println!("[INIT] Da tao thu muc mau '{STATIC_DIR}/' (index.html, style.css, info.json)");
    }
    Ok(())
}

fn guess_content_type(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()).unwrap_or("") {
        "html" | "htm" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" => "application/javascript; charset=utf-8",
        "json" => "application/json; charset=utf-8",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "txt" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

async fn serve_static_file(req_path: &str, keep_alive: bool) -> Vec<u8> {
    let rel = req_path.trim_start_matches("/static/").trim_start_matches('/');
    let rel = if rel.is_empty() { "index.html" } else { rel };

    if rel.contains("..") || rel.contains('\\') {
        return build_response("403 Forbidden", "text/plain; charset=utf-8", b"403 Forbidden: Path Traversal bi chan!", keep_alive);
    }

    let base_canon = match fs::canonicalize(STATIC_DIR) {
        Ok(p) => p,
        Err(_) => return build_response("500 Internal Server Error", "text/plain; charset=utf-8", b"Thieu thu muc public/", keep_alive),
    };

    let candidate: PathBuf = base_canon.join(rel);
    let file_canon = match fs::canonicalize(&candidate) {
        Ok(p) => p,
        Err(_) => return build_response("404 Not Found", "text/plain; charset=utf-8", b"404 Not Found: Khong tim thay file tinh", keep_alive),
    };

    if !file_canon.starts_with(&base_canon) || !file_canon.is_file() {
        return build_response("403 Forbidden", "text/plain; charset=utf-8", b"403 Forbidden", keep_alive);
    }

    match tokio::fs::read(&file_canon).await {
        Ok(bytes) => {
            let content_type = guess_content_type(&file_canon);
            build_response("200 OK", content_type, &bytes, keep_alive)
        }
        Err(_) => build_response("500 Internal Server Error", "text/plain; charset=utf-8", b"Loi doc file", keep_alive),
    }
}

async fn parse_request(
    reader: &mut BufReader<&mut TcpStream>,
) -> Result<Option<HttpRequest>, Box<dyn Error + Send + Sync>> {
    let mut request_line = String::new();
    let bytes_read = reader.read_line(&mut request_line).await?;
    if bytes_read == 0 {
        return Ok(None);
    }

    let trimmed = request_line.trim_end_matches(&['\r', '\n'][..]);
    let mut parts = trimmed.split_whitespace();
    let method = parts.next().ok_or("Thieu HTTP method")?.to_string();
    let path = parts.next().ok_or("Thieu HTTP path")?.to_string();
    let version = parts.next().ok_or("Thieu HTTP version")?.to_string();

    let mut headers = HashMap::new();
    loop {
        let mut line = String::new();
        let n = reader.read_line(&mut line).await?;
        if n == 0 {
            break;
        }
        let line = line.trim_end_matches(&['\r', '\n'][..]);
        if line.is_empty() {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }

    Ok(Some(HttpRequest {
        method,
        path,
        version,
        headers,
    }))
}

fn build_response(status: &str, content_type: &str, body: &[u8], keep_alive: bool) -> Vec<u8> {
    let conn_header = if keep_alive {
        format!("keep-alive\r\nKeep-Alive: timeout={KEEP_ALIVE_TIMEOUT_SECS}")
    } else {
        "close".to_string()
    };

    let header = format!(
        "HTTP/1.1 {status}\r\n\
         Content-Type: {content_type}\r\n\
         Content-Length: {}\r\n\
         Server: rust-http1-from-scratch\r\n\
         Connection: {conn_header}\r\n\
         \r\n",
        body.len()
    );
    let mut resp = header.into_bytes();
    resp.extend_from_slice(body);
    resp
}

// [M] Gửi phản hồi HTTP/1.1 dạng luồng (Chunked Transfer Encoding) không cần biết trước Content-Length
async fn send_chunked_stream(
    writer: &mut TcpStream,
    keep_alive: bool,
) -> Result<(), Box<dyn Error + Send + Sync>> { // [M]
    let conn_header = if keep_alive { // [M] Giữ kết nối Keep-Alive hoạt động tiếp sau khi luồng chunk kết thúc
        format!("keep-alive\r\nKeep-Alive: timeout={KEEP_ALIVE_TIMEOUT_SECS}") // [M]
    } else { // [M]
        "close".to_string() // [M]
    };

    // [M] Header khai báo Transfer-Encoding: chunked và tuyệt đối KHÔNG kèm Content-Length
    let header = format!( // [M]
        "HTTP/1.1 200 OK\r\n\
         Content-Type: text/plain; charset=utf-8\r\n\
         Transfer-Encoding: chunked\r\n\
         Server: rust-http1-from-scratch\r\n\
         Connection: {conn_header}\r\n\
         \r\n"
    );
    writer.write_all(header.as_bytes()).await?; // [M] Gửi phần Header trước để Client chuẩn bị nhận luồng
    writer.flush().await?; // [M] Xả ngay Header xuống socket

    for i in 1..=5 { // [M] Phát lần lượt 5 mảnh dữ liệu (chunk), mỗi mảnh cách nhau 500ms
        let msg = format!("[Chunk #{i}/5] Du lieu phan manh truyen theo thoi gian thuc\n"); // [M] Nội dung mảnh hiện tại
        let bytes = msg.as_bytes(); // [M] Lấy lát cắt byte để tính độ dài chính xác

        let size_line = format!("{:x}\r\n", bytes.len()); // [M] Ghi kích thước mảnh ở hệ cơ số 16 (HEX) + CRLF
        writer.write_all(size_line.as_bytes()).await?; // [M] Gửi dòng kích thước chunk
        writer.write_all(bytes).await?; // [M] Gửi phần dữ liệu của chunk
        writer.write_all(b"\r\n").await?; // [M] Kết thúc mỗi chunk bằng cặp \r\n
        writer.flush().await?; // [M] Đẩy ngay từng chunk ra mạng để Client nhận tức thì

        sleep(Duration::from_millis(500)).await; // [M] Nghỉ 500ms trước khi sinh chunk tiếp theo
    }

    writer.write_all(b"0\r\n\r\n").await?; // [M] Gửi chunk kích thước 0 (0\r\n\r\n) báo hiệu kết thúc luồng
    writer.flush().await?; // [M] Xả gói kết thúc ra socket
    Ok(()) // [M]
}

async fn handle_connection(mut stream: TcpStream) -> Result<(), Box<dyn Error + Send + Sync>> {
    let peer = stream.peer_addr()?;
    let mut reader = BufReader::new(&mut stream);
    let mut req_count = 0_u32;

    loop {
        let parsed = timeout(Duration::from_secs(KEEP_ALIVE_TIMEOUT_SECS), parse_request(&mut reader)).await;

        let req = match parsed {
            Err(_) => {
                println!("[HTTP {peer}] Keep-Alive timeout ({KEEP_ALIVE_TIMEOUT_SECS}s) sau {req_count} req -> dong TCP");
                break;
            }
            Ok(Ok(None)) => {
                println!("[HTTP {peer}] Client dong ket noi sau {req_count} req");
                break;
            }
            Ok(Ok(Some(r))) => r,
            Ok(Err(e)) => return Err(e),
        };

        req_count += 1;

        let client_wants_close = req
            .headers
            .get("connection")
            .map(|v| v.eq_ignore_ascii_case("close"))
            .unwrap_or(false);
        let keep_alive = req.version == "HTTP/1.1" && !client_wants_close;

        println!(
            "[HTTP <- {peer} | Req #{req_count}] {} {} {} (keep_alive={keep_alive})",
            req.method, req.path, req.version
        );

        if req.method == "GET" && req.path == "/stream" { // [M] Xử lý riêng endpoint /stream phát dữ liệu theo từng chunk
            send_chunked_stream(reader.get_mut(), keep_alive).await?; // [M] Truyền trực tiếp từng mảnh qua socket
            if !keep_alive { // [M] Đóng kết nối nếu Client không giữ Keep-Alive
                break; // [M]
            }
            continue; // [M] Quay lại vòng lặp chờ request kế tiếp trên cùng kết nối Keep-Alive
        }

        let response = match (req.method.as_str(), req.path.as_str()) {
            ("GET", "/") => {
                let html = "<h1>HTTP/1.1 From Scratch (Keep-Alive + Chunked)</h1>\
                            <ul>\
                              <li><a href='/headers'>/headers</a></li>\
                              <li><a href='/static/index.html'>/static/index.html</a></li>\
                              <li><a href='/static/info.json'>/static/info.json</a></li>\
                              <li><a href='/stream'>/stream (Chunked Transfer Encoding)</a></li>\
                            </ul>"; // [M] Bổ sung đường dẫn /stream lên trang chủ
                build_response("200 OK", "text/html; charset=utf-8", html.as_bytes(), keep_alive)
            }
            ("GET", "/headers") => {
                let mut body = String::from("=== Headers ban da gui len ===\n");
                for (k, v) in &req.headers {
                    body.push_str(&format!("{k}: {v}\n"));
                }
                build_response("200 OK", "text/plain; charset=utf-8", body.as_bytes(), keep_alive)
            }
            ("GET", p) if p.starts_with("/static") => {
                serve_static_file(p, keep_alive).await
            }
            _ => {
                let msg = format!("404 Not Found: khong tim thay '{}'", req.path);
                build_response("404 Not Found", "text/plain; charset=utf-8", msg.as_bytes(), keep_alive)
            }
        };

        reader.get_mut().write_all(&response).await?;
        reader.get_mut().flush().await?;

        if !keep_alive {
            break;
        }
    }

    Ok(())
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    ensure_sample_static_files()?;

    let addr = env::args()
        .nth(1)
        .unwrap_or_else(|| "127.0.0.1:18081".to_string());

    let listener = TcpListener::bind(&addr).await?;
    println!("[HTTP/1.1 SERVER] Dang lang nghe tai http://{addr}");

    loop {
        let (stream, _) = listener.accept().await?;
        tokio::spawn(async move {
            if let Err(e) = handle_connection(stream).await {
                eprintln!("[HTTP ERR] {e}");
            }
        });
    }
}

// 2. Chạy và kiểm tra luồng Chunked Transfer Encoding
// Terminal 1 (Chạy Server):
// cargo run
// Terminal 2 (Dùng -N / --no-buffer của curl.exe để thấy từng chunk hiện ra mỗi 0.5 giây và header Transfer-Encoding: chunked):
// curl.exe -i -N http://127.0.0.1:18081/stream

// Sang Bước 2 của http1-from-scratch: nâng cấp lên HTTP Keep-Alive (tái sử dụng 1 kết nối TCP cho nhiều request liên tiếp kèm Idle Timeout 10 giây) và phục vụ file tĩnh trong thư mục public/ (tự nhận diện Content-Type + chống lỗi Path Traversal ../).

use std::collections::HashMap;
use std::env;
use std::error::Error;
use std::fs; // [M] Tạo thư mục mẫu public/ và chuẩn hóa đường dẫn canonicalize() chống Path Traversal
use std::path::{Path, PathBuf}; // [M] Xử lý đường dẫn file tĩnh an toàn trên Windows/Linux
use std::time::Duration; // [M] Thiết lập thời gian chờ tối đa (Idle Timeout) cho kết nối Keep-Alive
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::timeout; // [M] Tự động đóng kết nối Keep-Alive nếu Client không gửi thêm request trong 10 giây

const KEEP_ALIVE_TIMEOUT_SECS: u64 = 10; // [M] Ngưỡng thời gian giữ kết nối TCP nhàn rỗi
const STATIC_DIR: &str = "public"; // [M] Thư mục gốc chứa các file tĩnh được phép phục vụ

#[derive(Debug)]
struct HttpRequest {
    method: String,
    path: String,
    version: String,
    headers: HashMap<String, String>,
}

// [M] Tạo sẵn thư mục public/ cùng vài file mẫu (HTML, CSS, JSON) nếu chưa có để test ngay
fn ensure_sample_static_files() -> Result<(), Box<dyn Error>> { // [M]
    let dir = Path::new(STATIC_DIR); // [M]
    if !dir.exists() { // [M] Chỉ tạo mới nếu thư mục chưa tồn tại
        fs::create_dir_all(dir)?; // [M] Tạo thư mục public/
        fs::write( // [M] Tạo file HTML mẫu
            dir.join("index.html"),
            "<!DOCTYPE html><html><head><link rel='stylesheet' href='/static/style.css'></head>\
             <body><h1>Static File Server (HTTP/1.1 Keep-Alive)</h1><p>Tai tu thu muc public/</p></body></html>",
        )?;
        fs::write( // [M] Tạo file CSS mẫu để kiểm tra Content-Type: text/css
            dir.join("style.css"),
            "body { font-family: sans-serif; background: #111; color: #0f0; padding: 2rem; }\n",
        )?;
        fs::write( // [M] Tạo file JSON mẫu để kiểm tra Content-Type: application/json
            dir.join("info.json"),
            "{\"server\": \"http1-from-scratch\", \"keep_alive\": true}\n",
        )?;
        println!("[INIT] Da tao thu muc mau '{STATIC_DIR}/' (index.html, style.css, info.json)"); // [M]
    }
    Ok(()) // [M]
}

// [M] Đoán MIME Content-Type dựa trên phần mở rộng của file tĩnh
fn guess_content_type(path: &Path) -> &'static str { // [M]
    match path.extension().and_then(|e| e.to_str()).unwrap_or("") { // [M] Lấy đuôi file
        "html" | "htm" => "text/html; charset=utf-8", // [M]
        "css" => "text/css; charset=utf-8", // [M]
        "js" => "application/javascript; charset=utf-8", // [M]
        "json" => "application/json; charset=utf-8", // [M]
        "png" => "image/png", // [M]
        "jpg" | "jpeg" => "image/jpeg", // [M]
        "txt" => "text/plain; charset=utf-8", // [M]
        _ => "application/octet-stream", // [M] Mặc định cho file nhị phân không rõ loại
    }
}

// [M] Đọc file tĩnh an toàn: chặn Path Traversal (vd: /static/../../Cargo.toml)
async fn serve_static_file(req_path: &str, keep_alive: bool) -> Vec<u8> { // [M]
    let rel = req_path.trim_start_matches("/static/").trim_start_matches('/'); // [M] Cắt tiền tố /static/ lấy đường dẫn tương đối
    let rel = if rel.is_empty() { "index.html" } else { rel }; // [M] Nếu chỉ gõ /static/ thì mặc định trả về index.html

    // [M] Chặn sớm các đường dẫn có chứa ".." hoặc dấu "\" bất thường
    if rel.contains("..") || rel.contains('\\') { // [M]
        return build_response("403 Forbidden", "text/plain; charset=utf-8", b"403 Forbidden: Path Traversal bi chan!", keep_alive); // [M]
    }

    let base_canon = match fs::canonicalize(STATIC_DIR) { // [M] Lấy đường dẫn tuyệt đối chuẩn của thư mục public/
        Ok(p) => p, // [M]
        Err(_) => return build_response("500 Internal Server Error", "text/plain; charset=utf-8", b"Thieu thu muc public/", keep_alive), // [M]
    };

    let candidate: PathBuf = base_canon.join(rel); // [M] Ghép đường dẫn file cần đọc
    let file_canon = match fs::canonicalize(&candidate) { // [M] Chuẩn hóa đường dẫn thực tế trên đĩa (trả Err nếu file không tồn tại)
        Ok(p) => p, // [M]
        Err(_) => return build_response("404 Not Found", "text/plain; charset=utf-8", b"404 Not Found: Khong tim thay file tinh", keep_alive), // [M]
    };

    // [M] Kiểm tra lớp 2: đảm bảo file thực tế vẫn nằm trọn bên trong thư mục public/
    if !file_canon.starts_with(&base_canon) || !file_canon.is_file() { // [M]
        return build_response("403 Forbidden", "text/plain; charset=utf-8", b"403 Forbidden", keep_alive); // [M]
    }

    match tokio::fs::read(&file_canon).await { // [M] Đọc nội dung file bất đồng bộ không chặn runtime
        Ok(bytes) => { // [M]
            let content_type = guess_content_type(&file_canon); // [M] Xác định Content-Type theo đuôi file
            build_response("200 OK", content_type, &bytes, keep_alive) // [M] Đóng gói HTTP Response
        }
        Err(_) => build_response("500 Internal Server Error", "text/plain; charset=utf-8", b"Loi doc file", keep_alive), // [M]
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

// [M] Thêm tham số keep_alive để gắn đúng header "Connection: keep-alive" hoặc "Connection: close"
fn build_response(status: &str, content_type: &str, body: &[u8], keep_alive: bool) -> Vec<u8> { // [M]
    let conn_header = if keep_alive { // [M] Chọn giá trị header Connection theo trạng thái Keep-Alive
        format!("keep-alive\r\nKeep-Alive: timeout={KEEP_ALIVE_TIMEOUT_SECS}") // [M] Báo thêm cho Client biết thời gian chờ tối đa
    } else { // [M]
        "close".to_string() // [M]
    };

    let header = format!(
        "HTTP/1.1 {status}\r\n\
         Content-Type: {content_type}\r\n\
         Content-Length: {}\r\n\
         Server: rust-http1-from-scratch\r\n\
         Connection: {conn_header}\r\n\
         \r\n", // [M] Thay Connection: close cố định bằng conn_header động
        body.len()
    );
    let mut resp = header.into_bytes();
    resp.extend_from_slice(body);
    resp
}

async fn handle_connection(mut stream: TcpStream) -> Result<(), Box<dyn Error + Send + Sync>> { // [M] Đồng bộ kiểu lỗi Send + Sync với parse_request

    let peer = stream.peer_addr()?;
    let mut reader = BufReader::new(&mut stream);
    let mut req_count = 0_u32; // [M] Đếm số request đã phục vụ trên CÙNG 1 kết nối TCP này

    loop { // [M] Vòng lặp Keep-Alive: tiếp tục đọc request mới trên cùng kết nối TCP thay vì đóng ngay
        // [M] Chờ request tiếp theo tối đa 10 giây; quá hạn sẽ tự đóng kết nối tránh rò rỉ socket
        let parsed = timeout(Duration::from_secs(KEEP_ALIVE_TIMEOUT_SECS), parse_request(&mut reader)).await; // [M]

        let req = match parsed { // [M] Phân nhánh kết quả chờ đọc request
            Err(_) => { // [M] Hết 10 giây nhàn rỗi
                println!("[HTTP {peer}] Keep-Alive timeout ({KEEP_ALIVE_TIMEOUT_SECS}s) sau {req_count} req -> dong TCP"); // [M]
                break; // [M]
            }
            Ok(Ok(None)) => { // [M] Client chủ động đóng kết nối (EOF)
                println!("[HTTP {peer}] Client dong ket noi sau {req_count} req"); // [M]
                break; // [M]
            }
            Ok(Ok(Some(r))) => r, // [M] Đọc thành công 1 HTTP Request mới
            Ok(Err(e)) => return Err(e), // [M] Lỗi cú pháp request hoặc lỗi socket
        };

        req_count += 1; // [M] Tăng bộ đếm request trên kết nối hiện tại

        // [M] Trong HTTP/1.1, Keep-Alive mặc định BẬT trừ khi Client gửi header "Connection: close"
        let client_wants_close = req // [M]
            .headers
            .get("connection")
            .map(|v| v.eq_ignore_ascii_case("close"))
            .unwrap_or(false);
        let keep_alive = req.version == "HTTP/1.1" && !client_wants_close; // [M]

        println!(
            "[HTTP <- {peer} | Req #{req_count}] {} {} {} (keep_alive={keep_alive})", // [M] In kèm số thứ tự request trên cùng 1 TCP
            req.method, req.path, req.version
        );

        let response = match (req.method.as_str(), req.path.as_str()) {
            ("GET", "/") => {
                let html = "<h1>HTTP/1.1 From Scratch (Keep-Alive)</h1>\
                            <ul>\
                              <li><a href='/headers'>/headers</a></li>\
                              <li><a href='/static/index.html'>/static/index.html</a></li>\
                              <li><a href='/static/info.json'>/static/info.json</a></li>\
                            </ul>"; // [M] Bổ sung link test file tĩnh
                build_response("200 OK", "text/html; charset=utf-8", html.as_bytes(), keep_alive) // [M]
            }
            ("GET", "/headers") => {
                let mut body = String::from("=== Headers ban da gui len ===\n");
                for (k, v) in &req.headers {
                    body.push_str(&format!("{k}: {v}\n"));
                }
                build_response("200 OK", "text/plain; charset=utf-8", body.as_bytes(), keep_alive) // [M]
            }
            ("GET", p) if p.starts_with("/static") => { // [M] Định tuyến mọi đường dẫn /static/* sang hàm phục vụ file tĩnh
                serve_static_file(p, keep_alive).await // [M]
            }
            _ => {
                let msg = format!("404 Not Found: khong tim thay '{}'", req.path);
                build_response("404 Not Found", "text/plain; charset=utf-8", msg.as_bytes(), keep_alive) // [M]
            }
        };

        // [M] Ghi phản hồi thông qua reader.get_mut() để giữ nguyên BufReader cho các request Keep-Alive kế tiếp
        reader.get_mut().write_all(&response).await?; // [M]
        reader.get_mut().flush().await?; // [M]

        if !keep_alive { // [M] Nếu Client yêu cầu đóng (hoặc dùng HTTP/1.0) thì thoát vòng lặp
            break; // [M]
        }
    }

    Ok(())
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    ensure_sample_static_files()?; // [M] Tạo thư mục public/ mẫu trước khi mở cổng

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


// 2. Chạy và kiểm tra Keep-Alive + File tĩnh + Chặn Path Traversal
// Terminal 1 (Chạy Server):
// cargo run
// Terminal 2 (Test Keep-Alive — gửi 3 request liên tiếp trên CÙNG 1 kết nối TCP):
// # Quan sát log Server: cả 3 request đều có chung 1 IP:Port với Req #1, Req #2, Req #3
// curl.exe -i http://127.0.0.1:18081/ http://127.0.0.1:18081/static/info.json http://127.0.0.1:18081/static/style.css
// Terminal 2 (Test chặn Path Traversal ../):
// # Phải trả về 403 Forbidden
// curl.exe --path-as-is -i http://127.0.0.1:18081/static/../Cargo.toml
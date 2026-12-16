use std::collections::HashMap; // Lưu trữ danh sách HTTP Headers dưới dạng cặp Key -> Value
use std::env; // Đọc tham số dòng lệnh nếu muốn đổi địa chỉ IP:Port
use std::error::Error; // Kiểu lỗi tổng quát Box<dyn Error>
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader}; // Đọc từng dòng kết thúc bằng \r\n và ghi dữ liệu ra socket
use tokio::net::{TcpListener, TcpStream}; // Socket TCP bất đồng bộ của tokio

// Cấu trúc đại diện cho 1 HTTP Request sau khi phân tích từ luồng byte thô
#[derive(Debug)]
struct HttpRequest {
    method: String,                  // Phương thức HTTP (GET, POST, HEAD...)
    path: String,                    // Đường dẫn yêu cầu (vd: "/", "/headers")
    version: String,                 // Phiên bản giao thức (vd: "HTTP/1.1")
    headers: HashMap<String, String>, // Danh sách header (key đã chuyển về chữ thường)
}

// Đọc và phân tích phần Header của 1 HTTP/1.1 Request từ BufReader
async fn parse_request(
    reader: &mut BufReader<&mut TcpStream>,
) -> Result<Option<HttpRequest>, Box<dyn Error>> {
    let mut request_line = String::new(); // Chuỗi chứa dòng đầu tiên (Request Line)
    let bytes_read = reader.read_line(&mut request_line).await?; // Đọc tới ký tự '\n' đầu tiên
    if bytes_read == 0 {
        return Ok(None); // Trả về None nếu Client đã đóng kết nối (EOF)
    }

    let trimmed = request_line.trim_end_matches(&['\r', '\n'][..]); // Cắt bỏ cặp ký tự kết thúc dòng CRLF (\r\n)
    let mut parts = trimmed.split_whitespace(); // Tách dòng đầu thành 3 phần theo khoảng trắng
    let method = parts.next().ok_or("Thieu HTTP method")?.to_string(); // Phần 1: Method (GET, POST...)
    let path = parts.next().ok_or("Thieu HTTP path")?.to_string(); // Phần 2: Path (/...)
    let version = parts.next().ok_or("Thieu HTTP version")?.to_string(); // Phần 3: Version (HTTP/1.1)

    let mut headers = HashMap::new(); // Khởi tạo bảng lưu các dòng Header
    loop {
        let mut line = String::new(); // Bộ đệm tạm cho từng dòng Header
        let n = reader.read_line(&mut line).await?; // Đọc 1 dòng Header tiếp theo
        if n == 0 {
            break; // Dừng nếu socket bị đóng bất ngờ
        }
        let line = line.trim_end_matches(&['\r', '\n'][..]); // Bỏ \r\n cuối dòng
        if line.is_empty() {
            break; // Gặp dòng trống (\r\n\r\n) -> kết thúc phần Headers của HTTP Request
        }
        if let Some((k, v)) = line.split_once(':') { // Tách tên header và giá trị tại dấu ':' đầu tiên
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string()); // Chuẩn hóa key về chữ thường để tra cứu dễ dàng
        }
    }

    Ok(Some(HttpRequest {
        method,
        path,
        version,
        headers,
    }))
}

// Tự lắp ghép gói tin HTTP/1.1 Response chuẩn theo đúng quy cách RFC 9112
fn build_response(status: &str, content_type: &str, body: &[u8]) -> Vec<u8> {
    let header = format!(
        "HTTP/1.1 {status}\r\n\
         Content-Type: {content_type}\r\n\
         Content-Length: {}\r\n\
         Server: rust-http1-from-scratch\r\n\
         Connection: close\r\n\
         \r\n", // Dòng trống \r\n bắt buộc để ngăn cách Headers và Body
        body.len() // Độ dài chính xác tính theo byte của phần Body
    );
    let mut resp = header.into_bytes(); // Chuyển phần Header sang mảng byte
    resp.extend_from_slice(body); // Nối phần Body ngay sau Header
    resp // Trả về toàn bộ gói tin HTTP Response hoàn chỉnh
}

// Xử lý 1 kết nối TCP đến từ trình duyệt hoặc curl
async fn handle_connection(mut stream: TcpStream) -> Result<(), Box<dyn Error>> {
    let peer = stream.peer_addr()?; // Lấy địa chỉ IP:Port của Client
    let mut reader = BufReader::new(&mut stream); // Bọc TcpStream trong BufReader để dùng read_line()

    // Phân tích HTTP Request từ luồng TCP
    let Some(req) = parse_request(&mut reader).await? else {
        return Ok(()); // Client kết nối rồi đóng ngay mà không gửi gì
    };

    println!("[HTTP <- {peer}] {} {} {}", req.method, req.path, req.version); // In log request nhận được

    // Định tuyến thủ công dựa trên (method, path)
    let response = match (req.method.as_str(), req.path.as_str()) {
        ("GET", "/") => {
            let html = "<h1>HTTP/1.1 From Scratch (Rust)</h1><p>Thu truy cap <a href='/headers'>/headers</a></p>";
            build_response("200 OK", "text/html; charset=utf-8", html.as_bytes()) // Trả về trang HTML đơn giản
        }
        ("GET", "/headers") => {
            let mut body = String::from("=== Headers ban da gui len ===\n"); // Tạo nội dung text liệt kê toàn bộ header
            for (k, v) in &req.headers {
                body.push_str(&format!("{k}: {v}\n")); // Ghép từng cặp key: value
            }
            build_response("200 OK", "text/plain; charset=utf-8", body.as_bytes()) // Trả về dạng text thuần
        }
        _ => {
            let msg = format!("404 Not Found: khong tim thay '{}'", req.path); // Nội dung báo lỗi 404
            build_response("404 Not Found", "text/plain; charset=utf-8", msg.as_bytes()) // Trả về mã 404
        }
    };

    // Lấy lại quyền ghi trực tiếp trên TcpStream và đẩy toàn bộ Response về Client
    let stream_ref = reader.into_inner(); // Gỡ BufReader để lấy lại &mut TcpStream
    stream_ref.write_all(&response).await?; // Ghi toàn bộ byte của HTTP Response xuống socket
    stream_ref.flush().await?; // Đảm bảo dữ liệu được xả ngay ra mạng

    Ok(())
}

#[tokio::main] // Khởi tạo runtime bất đồng bộ tokio
async fn main() -> Result<(), Box<dyn Error>> {
    let addr = env::args() // Đọc địa chỉ lắng nghe từ tham số 1 (mặc định 127.0.0.1:18081)
        .nth(1)
        .unwrap_or_else(|| "127.0.0.1:18081".to_string());

    let listener = TcpListener::bind(&addr).await?; // Mở cổng TCP lắng nghe kết nối HTTP
    println!("[HTTP/1.1 SERVER] Dang lang nghe tai http://{addr}");

    loop { // Vòng lặp vô hạn chờ các Client mới kết nối
        let (stream, _) = listener.accept().await?; // Chấp nhận 1 kết nối TCP mới
        tokio::spawn(async move { // Xử lý mỗi kết nối trên 1 task tokio độc lập
            if let Err(e) = handle_connection(stream).await { // Gọi hàm xử lý HTTP
                eprintln!("[HTTP ERR] {e}"); // In lỗi nếu request sai định dạng hoặc ngắt kết nối đột ngột
            }
        });
    }
}


// 4. Chạy và kiểm tra
// Terminal 1 (Chạy Server):
// cargo run
// Terminal 2 (Test bằng curl.exe hoặc mở trình duyệt vào [http://127.0.0.1:18081](http://127.0.0.1:18081)):
// # Xem đầy đủ HTTP Response Header + Body
// curl.exe -i http://127.0.0.1:18081/
// curl.exe -i http://127.0.0.1:18081/headers
// curl.exe -i http://127.0.0.1:18081/khong-ton-tai

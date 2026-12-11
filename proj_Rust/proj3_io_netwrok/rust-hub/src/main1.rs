// Bước 1: Raw HTTP/1.1 Parser & API Key Gate (src/main.rs)

use bytes::BytesMut; //Bộ đệm byte động tối ưu cho mạng (giống Vec<u8> nhưng hỗ trợ cắt/tách zero-copy, rất hợp khi ghép gói TCP bị phân mảnh).
use std::collections::HashMap; //Lưu danh sách các cặp Header-Name: Header-Value sau khi parse.
use tokio::io::{AsyncReadExt, AsyncWriteExt}; //Cung cấp các hàm đọc/ghi bất đồng bộ như .read_buf(), .write_all(), .flush().
use tokio::net::{TcpListener, TcpStream}; //để mở cổng lắng nghe kết nối; TcpStream đại diện cho 1 kết nối TCP đang hoạt động với 1 Client.

const LISTEN_ADDR: &str = "127.0.0.1:18080"; //Địa chỉ IP loopback và cổng 8080 mà Server sẽ mở.
const MASTER_API_KEY: &str = "super-secret-hub-key"; //Khóa bí mật dùng để xác thực Worker ở endpoint /ws.
const MAX_HEADER_BYTES: usize = 8 * 1024; // Chặn tấn công tràn bộ nhớ header (8 KB) Giới hạn tối đa 8 KB cho phần HTTP Header để tránh bị tấn công làm tràn RAM.

// =========================================================================
// KHỐI 1: CẤU TRÚC HTTP REQUEST & BỘ PARSE THỦ CÔNG TỪ BYTE THÔ
// =========================================================================
//Cấu trúc lưu thông tin đã bóc tách từ một HTTP Request (ví dụ: GET, /ws, HTTP/1.1, và bảng headers).
#[derive(Debug)]
struct HttpRequest {
    method: String,
    path: String,
    version: String,
    headers: HashMap<String, String>, // Key luôn được chuyển về chữ thường (lowercase)
}

// Tìm vị trí chuỗi kết thúc phần Header của HTTP/1.1: "\r\n\r\n"
fn find_header_end(buf: &[u8]) -> Option<usize> {
    //buf.windows(4): Trượt một cửa sổ rộng 4 byte liên tiếp dọc theo mảng buf
    //.position(|w| w == b"\r\n\r\n"): Trả về vị trí (Some(index)) ngay khi gặp chuỗi \r\n\r\n (dấu hiệu kết thúc phần Header trong chuẩn HTTP/1.1), hoặc None nếu chưa nhận đủ.
    buf.windows(4).position(|w| w == b"\r\n\r\n") 
}

// Parse mảng byte phần header thành struct HttpRequest
fn parse_http_request(raw: &[u8]) -> Result<HttpRequest, &'static str> {
    //Ép lát cắt byte sang chuỗi UTF-8; nếu có byte lỗi thì trả về Err ngay.
    let text = std::str::from_utf8(raw).map_err(|_| "Header khong phai UTF-8 hop le")?;
    //Cắt toàn bộ header thành từng dòng theo ký tự xuống dòng chuẩn HTTP (\r\n).
    let mut lines = text.split("\r\n");

    // 1. Dòng đầu tiên (Request Line): vd "GET /health HTTP/1.1"
    let request_line = lines.next().ok_or("Thieu Request Line")?;
    let mut parts = request_line.split_whitespace(); //Tách dòng đầu theo khoảng trắng để lần lượt lấy method, path, version.
    let method = parts.next().ok_or("Thieu HTTP Method")?.to_string();
    let path = parts.next().ok_or("Thieu Path")?.to_string();
    let version = parts.next().ok_or("Thieu HTTP Version")?.to_string();

    //Từ chối nếu không phải chuẩn HTTP/1.0 hoặc HTTP/1.1.
    if !version.starts_with("HTTP/1.") {
        return Err("Chi ho tro HTTP/1.x");
    }

    // 2. Các dòng tiếp theo (Headers): vd "X-API-Key: super-secret-hub-key"
    //Tạo bảng băm lưu các header.
    let mut headers = HashMap::new();
    for line in lines {
        if line.is_empty() { //Gặp dòng trống thì dừng
            break;
        }
        if let Some((k, v)) = line.split_once(':') { //Tách tại dấu : đầu tiên thành khóa k và giá trị v.
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string()); //Xóa khoảng trắng thừa và chuyển khóa về chữ thường để tra cứu không bị phân biệt hoa/thường.
        }
    }

    //Trả về struct đã parse xong
    Ok(HttpRequest {
        method,
        path,
        version,
        headers,
    })
}

// =========================================================================
// KHỐI 2: ĐÓNG GÓI & GỬI HTTP/1.1 RESPONSE CHUẨN
// =========================================================================
//Tự ghép chuỗi phản hồi đúng chuẩn HTTP/1.1 gồm: dòng trạng thái, kiểu dữ liệu, độ dài body (Content-Length tính bằng byte), báo đóng kết nối sau khi gửi (Connection: close), dòng trống \r\n\r\n, và nội dung body.
async fn send_http_response(
    stream: &mut TcpStream,
    status_code: u16,
    reason: &str,
    body: &str,
) -> tokio::io::Result<()> {
    let resp = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        status_code,
        reason,
        body.len(),
        body
    );
    //Đẩy toàn bộ byte phản hồi xuống socket TCP.
    stream.write_all(resp.as_bytes()).await?;
    //Đảm bảo bộ đệm được xả đi hết.
    stream.flush().await
}

// =========================================================================
// KHỐI 3: XỬ LÝ TỪNG KẾT NỐI TCP (CHẠY SONG SONG TRÊN TOKIO TASK)
// =========================================================================
async fn handle_connection(mut stream: TcpStream, peer: std::net::SocketAddr) {
    // Dùng BytesMut để gom dữ liệu vì 1 HTTP Request có thể bị TCP cắt thành nhiều gói nhỏ
    //Cấp phát sẵn bộ đệm 4 KB để hứng dữ liệu từ TCP stream.
    let mut buf = BytesMut::with_capacity(4096);

    //Vòng lặp đọc bất đồng bộ cho tới khi gom đủ phần Header:
    let header_end = loop {
        //Chờ dữ liệu từ mạng đổ nối tiếp vào cuối buf.
        match stream.read_buf(&mut buf).await {
            Ok(0) => return, // Client đóng kết nối trước khi gửi xong header
            //Mỗi lần có thêm byte mới, kiểm tra xem đã xuất hiện \r\n\r\n chưa; nếu có thì thoát vòng lặp và trả về vị trí pos.
            Ok(_) => {
                if let Some(pos) = find_header_end(&buf) {
                    break pos;
                }
                //Nếu quá 8 KB mà vẫn chưa thấy kết thúc header $\rightarrow$ trả mã lỗi 431 và ngắt kết nối.
                if buf.len() > MAX_HEADER_BYTES {
                    let _ = send_http_response(&mut stream, 431, "Request Header Fields Too Large", "Header qua lon").await;
                    return;
                }
            }
            //Lỗi mạng $\rightarrow$ in log và thoát.
            Err(e) => {
                eprintln!("[{}] Loi doc TCP: {}", peer, e);
                return;
            }
        }
    };

    // Parse phần header (từ byte 0 tới trước "\r\n\r\n")
    //Đưa lát cắt từ đầu buf tới trước \r\n\r\n vào hàm parse; nếu sai cú pháp thì trả 400 Bad Request.
    let req = match parse_http_request(&buf[..header_end]) {
        Ok(r) => r,
        Err(msg) => {
            let _ = send_http_response(&mut stream, 400, "Bad Request", msg).await;
            return;
        }
    };

    println!("[{}] {} {} ({})", peer, req.method, req.path, req.version);

    // Định tuyến cơ bản
    match (req.method.as_str(), req.path.as_str()) {
        // Endpoint kiểm tra sống (không cần API key)
        ("GET", "/health") => {
            //Trả 200 OK với nội dung "rust-hub: OK\n"
            let _ = send_http_response(&mut stream, 200, "OK", "rust-hub: OK\n").await;
        }

        // Endpoint dành cho Worker kết nối lên (bắt buộc kiểm tra X-API-Key)
        ("GET", "/ws") => {
            //Tra khóa "x-api-key" trong req.headers và so sánh với MASTER_API_KEY. Nếu sai hoặc thiếu $\rightarrow$ trả 401 Unauthorized và dừng. Nếu đúng $\rightarrow$ trả 200 OK (Bước 2 sẽ thay đoạn này bằng WebSocket Handshake 101).
            let key_ok = req
                .headers
                .get("x-api-key")
                .map(|v| v == MASTER_API_KEY)
                .unwrap_or(false);

            if !key_ok {
                println!("[{}] [TU CHOI] Sai hoac thieu X-API-Key!", peer);
                let _ = send_http_response(&mut stream, 401, "Unauthorized", "Invalid X-API-Key\n").await;
                return;
            }

            // Ở Bước 2 ta sẽ nâng cấp kết nối này lên WebSocket (101 Switching Protocols)
            let _ = send_http_response(
                &mut stream,
                200,
                "OK",
                "X-API-Key hop le! San sang nang cap WebSocket o Buoc 2.\n",
            )
            .await;
        }

        _ => {
            let _ = send_http_response(&mut stream, 404, "Not Found", "Not Found\n").await;
        }
    }
}

// =========================================================================
// KHỐI 4: VÒNG LẶP ACCEPT BẤT ĐỒNG BỘ (C10K READY)
// =========================================================================
//Macro khởi tạo bộ chạy đa luồng bất đồng bộ (Tokio Runtime) để chạy được async fn main().
#[tokio::main]
async fn main() -> tokio::io::Result<()> {
    //Mở cổng 127.0.0.1:8080 chờ kết nối.
    let listener = TcpListener::bind(LISTEN_ADDR).await?;
    println!("[rust-hub] Raw HTTP/1.1 Server dang lang nghe tai http://{}", LISTEN_ADDR);
    println!("[rust-hub] Endpoints: GET /health | GET /ws (yeu cau header X-API-Key)\n");

    //Vòng lặp vô tận nhận từng kết nối mới; peer là địa chỉ IP:Port của Client.
    loop {
        let (stream, peer) = listener.accept().await?;
        // Đẩy mỗi kết nối vào 1 green-thread (Tokio task) cực nhẹ -> chịu tải hàng chục nghìn kết nối
        //Giao kết nối vừa nhận cho một Tokio task chạy nền độc lập, nhờ đó vòng lặp chính lập tức quay lại accept() đón Client tiếp theo mà không bị nghẽn.
        tokio::spawn(async move {
            handle_connection(stream, peer).await;
        });
    }
}

// 3 chi tiết mạng quan trọng ở Bước 1:
// TCP là luồng byte (Stream), không phải gói tin (Message): Không bao giờ được giả định 1 lần read() sẽ nhận đủ cả HTTP Request. Vòng lặp read_buf(&mut buf) kết hợp find_header_end(&buf) (\r\n\r\n) đảm bảo dù request bị mạng xé làm 5 mảnh vẫn ghép lại chính xác.

// Bảo vệ bộ nhớ (MAX_HEADER_BYTES = 8 KB): Nếu không giới hạn kích thước BytesMut, một client xấu chỉ cần gửi dữ liệu liên tục không có \r\n\r\n là có thể làm tràn RAM Server (Slowloris / Header Flood).

// Chuẩn hóa Header Key về chữ thường: Theo chuẩn HTTP/1.1, tên header không phân biệt hoa thường (X-API-Key và x-api-key là một). Đưa hết về to_ascii_lowercase() giúp tra cứu trong HashMap không bao giờ bị hụt.

// Chạy thử Bước 1:
// Cửa sổ 1: Khởi chạy server:

// PowerShell


// cargo run
// Cửa sổ 2: Test bằng curl.exe có sẵn trên Windows:

// PowerShell


// # 1. Test /health (200 OK)
// curl.exe -i http://127.0.0.1:8080/health

// # 2. Test /ws không có API Key (bị chặn 401 Unauthorized)
// curl.exe -i http://127.0.0.1:18080/ws

// # 3. Test /ws có đúng API Key (200 OK)
// curl.exe -i -H "X-API-Key: super-secret-hub-key" http://127.0.0.1:18080/ws

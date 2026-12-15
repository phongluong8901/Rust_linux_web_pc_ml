use futures_util::{SinkExt, StreamExt}; // Trait gửi (`send`) và nhận (`next`) thông điệp qua luồng WebSocket
use serde::Deserialize; // Macro tự động sinh bộ giải mã JSON từ phản hồi HTTP của trình duyệt
use serde_json::{json, Value}; // Macro `json!` tạo gói lệnh CDP nhanh và kiểu `Value` đọc JSON động
use std::env; // Đọc tham số dòng lệnh người dùng truyền vào (`tabs` | `goto` | `eval`)
use tokio_tungstenite::connect_async; // Hàm mở kết nối WebSocket bất đồng bộ tới `ws://127.0.0.1:9222/...`
use tokio_tungstenite::tungstenite::Message; // Kiểu gói tin WebSocket (Text, Binary, Ping, Close...)

const CDP_HTTP_ENDPOINT: &str = "http://127.0.0.1:9222/json"; // Cổng mặc định liệt kê các tab của Chrome/Edge

#[derive(Deserialize, Debug)] // Cho phép serde phân tích JSON từ `/json` thành struct TargetInfo
struct TargetInfo {
    id: String,    // Mã định danh duy nhất của tab trong trình duyệt
    title: String, // Tiêu đề hiện tại của trang web trong tab
    url: String,   // Địa chỉ URL tab đang mở
    #[serde(rename = "type")] // Đổi tên trường `type` trong JSON (vì `type` là từ khóa của Rust)
    target_type: String, // Loại đối tượng: "page" (tab thường), "background_page", "worker"...
    #[serde(rename = "webSocketDebuggerUrl")]
    // Ánh xạ khóa camelCase của CDP sang snake_case của Rust
    ws_url: Option<String>, // Địa chỉ WebSocket riêng để điều khiển tab (None nếu tab đang bận)
}

// Gọi HTTP GET tới cổng 9222 để lấy danh sách toàn bộ tab trình duyệt đang mở
async fn fetch_open_pages() -> Result<Vec<TargetInfo>, Box<dyn std::error::Error>> {
    let targets: Vec<TargetInfo> = reqwest::get(CDP_HTTP_ENDPOINT) // Gửi yêu cầu HTTP GET tới trình duyệt
        .await // Chờ trình duyệt phản hồi bất đồng bộ
        .map_err(|e| { // Bắt lỗi nếu trình duyệt chưa bật cờ `--remote-debugging-port=9222`
            format!("Khong ket noi duoc toi {CDP_HTTP_ENDPOINT} (hay mo Chrome/Edge voi --remote-debugging-port=9222): {e}")
        })?
        .json() // Giải mã nội dung JSON trả về thành Vec<TargetInfo>
        .await?; // Chờ đọc xong toàn bộ body JSON

    // Chỉ giữ lại các tab trang web thực thụ (`type == "page"`), loại bỏ extension/worker ngầm
    let pages = targets
        .into_iter() // Chuyển Vec thành iterator sở hữu phần tử
        .filter(|t| t.target_type == "page") // Lọc đúng các tab hiển thị cho người dùng
        .collect(); // Gom lại thành Vec<TargetInfo>

    Ok(pages) // Trả về danh sách tab hợp lệ
}

// Mở WebSocket tới 1 tab, gửi 1 lệnh CDP dạng JSON-RPC và chờ đúng gói phản hồi khớp `id`
async fn send_cdp_command(
    ws_url: &str,   // Đường dẫn WebSocketDebuggerUrl của tab mục tiêu
    req_id: u64,    // Số thứ tự yêu cầu để đối chiếu phản hồi từ trình duyệt
    method: &str,   // Tên hàm CDP (vd: "Page.navigate", "Runtime.evaluate")
    params: Value,  // Tham số JSON đi kèm lệnh CDP
) -> Result<Value, Box<dyn std::error::Error>> {
    let (mut ws_stream, _) = connect_async(ws_url).await?; // Thiết lập bắt tay WebSocket với tab trình duyệt

    let payload = json!({ // Đóng gói bản tin chuẩn giao thức Chrome DevTools Protocol
        "id": req_id,     // Mã định danh yêu cầu
        "method": method, // Tên lệnh điều khiển
        "params": params, // Đối tượng tham số đầu vào
    });

    ws_stream
        .send(Message::Text(payload.to_string().into())) // Chuyển JSON thành chuỗi và đẩy qua WebSocket
        .await?; // Chờ gửi xong frame lên socket

    // Đọc liên tục các bản tin trả về từ trình duyệt (bỏ qua event ngầm cho tới khi gặp đúng `id`)
    while let Some(frame) = ws_stream.next().await {
        let msg = frame?; // Giải nén frame WebSocket, trả lỗi nếu kết nối bị ngắt giữa chừng
        if let Message::Text(text) = msg { // Chỉ xử lý các bản tin văn bản JSON
            let parsed: Value = serde_json::from_str(&text)?; // Parse chuỗi JSON thành cây Value
            if parsed.get("id").and_then(|v| v.as_u64()) == Some(req_id) { // Kiểm tra có khớp `req_id` đã gửi không
                if let Some(err) = parsed.get("error") { // Kiểm tra trình duyệt có báo lỗi thực thi lệnh không
                    return Err(format!("Loi tu CDP ({method}): {err}").into()); // Trả chi tiết lỗi CDP
                }
                return Ok(parsed); // Trả về toàn bộ gói JSON kết quả của lệnh
            }
        }
    }

    Err("Ket noi WebSocket dong truoc khi nhan duoc phan hoi tu trinh duyet".into()) // Báo lỗi nếu mất kết nối sớm
}

// Lấy URL WebSocket của tab đầu tiên đang sẵn sàng để điều khiển
async fn get_active_tab_ws() -> Result<(String, String), Box<dyn std::error::Error>> {
    let pages = fetch_open_pages().await?; // Lấy danh sách các tab đang mở
    let first_page = pages
        .into_iter() // Duyệt qua danh sách tab
        .find(|p| p.ws_url.is_some()) // Chọn tab đầu tiên có sẵn `webSocketDebuggerUrl`
        .ok_or("Khong tim thay tab nao san sang (hoac tab dang bi DevTools khac mo)")?; // Báo lỗi nếu không có

    let ws_url = first_page.ws_url.unwrap(); // Lấy chuỗi URL WebSocket chắc chắn tồn tại
    Ok((first_page.title, ws_url)) // Trả về cặp (tiêu đề tab, đường dẫn WebSocket)
}

#[tokio::main] // Macro khởi tạo runtime đa luồng Tokio cho hàm main bất đồng bộ
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = env::args().collect(); // Thu thập toàn bộ tham số dòng lệnh

    match args.get(1).map(String::as_str) { // Phân nhánh theo lệnh chính
        None | Some("tabs") => { // Lệnh 1: Liệt kê toàn bộ tab đang mở
            let pages = fetch_open_pages().await?; // Gọi HTTP lấy danh sách tab
            println!("Tim thay {} tab dang mo:\n", pages.len()); // In tổng số tab
            for (idx, p) in pages.iter().enumerate() { // Duyệt từng tab kèm số thứ tự
                println!("[{}] {}", idx + 1, p.title); // In tiêu đề tab
                println!("    URL : {}", p.url); // In địa chỉ web hiện tại
                println!("    ID  : {}", p.id); // In mã ID của tab
                println!(
                    "    WS  : {}\n",
                    p.ws_url.as_deref().unwrap_or("(Dang bi khoa boi DevTools khac)") // In link WebSocket
                );
            }
        }
        Some("goto") => { // Lệnh 2: Điều hướng tab đang mở tới một URL mới
            let Some(url) = args.get(2) else { // Kiểm tra người dùng có truyền URL không
                eprintln!("Cach dung: cargo run -- goto <url>"); // In cú pháp đúng nếu thiếu
                return Ok(()); // Thoát sớm
            };
            let (title, ws_url) = get_active_tab_ws().await?; // Lấy WebSocket của tab đầu tiên
            println!("[CDP] Dang dieu huong tab '{title}' -> {url}"); // Thông báo tab sắp chuyển trang
            let res = send_cdp_command(
                &ws_url,                 // Kênh WebSocket của tab
                1,                       // ID gói tin = 1
                "Page.navigate",         // Lệnh CDP điều hướng trang
                json!({ "url": url }),   // Tham số URL đích
            )
            .await?; // Chờ trình duyệt xác nhận bắt đầu tải trang
            println!("[OK] Ket qua dieu huong: {}", res["result"]); // In frameId xác nhận thành công
        }
        Some("eval") => { // Lệnh 3: Chạy trực tiếp biểu thức JavaScript trong ngữ cảnh trang web
            let Some(expr) = args.get(2) else { // Kiểm tra có truyền đoạn mã JS không
                eprintln!("Cach dung: cargo run -- eval \"<bieu_thuc_js>\""); // In hướng dẫn nếu thiếu
                return Ok(()); // Thoát sớm
            };
            let (title, ws_url) = get_active_tab_ws().await?; // Lấy WebSocket của tab đầu tiên
            println!("[CDP] Thuc thi JS tren tab '{title}': {expr}"); // In thông tin tab và câu lệnh JS
            let res = send_cdp_command(
                &ws_url,                                                    // Kênh WebSocket của tab
                1,                                                          // ID gói tin = 1
                "Runtime.evaluate",                                         // Lệnh CDP thực thi JavaScript
                json!({ "expression": expr, "returnByValue": true }),       // Trả giá trị kết quả trực tiếp dạng JSON
            )
            .await?; // Chờ V8 engine trên trình duyệt chạy xong và trả kết quả
            println!("[RESULT] {}", res["result"]["result"]); // In kiểu dữ liệu và giá trị trả về từ JS
        }
        Some(other) => { // Trường hợp nhập sai tên lệnh
            eprintln!("Lenh khong hop le: '{other}'."); // Thông báo lỗi
            eprintln!("Cach dung:"); // In danh sách lệnh hỗ trợ
            eprintln!("  cargo run -- tabs"); // Liệt kê tab
            eprintln!("  cargo run -- goto <url>"); // Chuyển trang
            eprintln!("  cargo run -- eval \"<js_expression>\""); // Chạy JS
        }
    }

    Ok(()) // Kết thúc chương trình thành công
}

// 4. Chạy và kiểm tra
// Mở một cửa sổ Edge hoặc Chrome bật sẵn cổng gỡ lỗi 9222 (dùng profile tạm $env:TEMP\cdp-profile để không đụng cửa sổ trình duyệt chính bạn đang dùng):
// # Chạy bằng Microsoft Edge (có sẵn trên Windows):
// Start-Process "msedge.exe" "--remote-debugging-port=9222 --user-data-dir=$env:TEMP\cdp-profile https://example.com"

// # Hoặc nếu dùng Google Chrome:
// # Start-Process "chrome.exe" "--remote-debugging-port=9222 --user-data-dir=$env:TEMP\cdp-profile https://example.com"
// Chạy cdp-inspector điều khiển tab đó từ Rust:
// # 1. Xem danh sách tab và WebSocket Debugger URL
// cargo run -- tabs

// # 2. Chạy JavaScript lấy tiêu đề và số lượng thẻ <a> trên trang
// cargo run -- eval "document.title + ' | links: ' + document.querySelectorAll('a').length"

// # 3. Điều hướng tab sang trang mới
// cargo run -- goto https://www.rust-lang.org

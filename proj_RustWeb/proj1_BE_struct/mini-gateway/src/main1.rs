use axum::{
    body::{to_bytes, Body}, //dùng để đọc toàn bộ dữ liệu thân (body) của HTTP request thành mảng byte; Body là kiểu dữ liệu thân của response trả về cho client.
    extract::{Request, State}, //Request chứa toàn bộ thông tin HTTP request gửi tới; State là bộ trích xuất giúp handler lấy dữ liệu dùng chung của server.
    http::{HeaderName, HeaderValue, StatusCode}, //Các kiểu chuẩn của HTTP gồm tên header, giá trị header và mã trạng thái (200, 413, 502...).
    response::{IntoResponse, Response}, //Response là kiểu trả về chuẩn của Axum; IntoResponse giúp biến nhanh một tuple như (StatusCode::OK, "text") thành HTTP Response hoàn chỉnh.
    Router, //Bộ định tuyến đường dẫn (URL) của Axum.
};
use reqwest::Client; //HTTP Client dùng để Gateway gửi tiếp request sang backend đích.
use std::sync::Arc; //Con trỏ thông minh đếm tham chiếu an toàn đa luồng, giúp chia sẻ dữ liệu giữa nhiều request mà không cần copy.
use tokio::net::TcpListener; //Lắng nghe kết nối TCP bất đồng bộ.

//#[derive(Clone)]: Tự động sinh hàm clone() cho struct. Axum bắt buộc State phải clone được để cấp cho từng request.
#[derive(Clone)]
struct GatewayState {
    client: Client, //Giữ sẵn một pool kết nối HTTP tới backend để tái sử dụng, tránh tốn thời gian tạo kết nối mới mỗi lần có request. 
    upstream_url: Arc<String>, //Lưu địa chỉ backend đích ([http://127.0.0.1:9001](http://127.0.0.1:9001)). Bọc trong Arc để khi clone chỉ tăng bộ đếm tham chiếu chứ không nhân bản chuỗi trong RAM.
}

/// Handler nhận mọi request tới Gateway và chuyển tiếp sang Upstream (Lõi Reverse Proxy)
//Khai báo hàm xử lý bất đồng bộ; Axum tự động truyền state dùng chung và req gốc của client vào.
async fn proxy_handler(State(state): State<GatewayState>, req: Request) -> Response {
    //Lấy phương thức HTTP (GET, POST, PUT...).
    let method = req.method().clone();
    //Lấy phần đường dẫn kèm query string (ví dụ /api/users?page=2). Nếu không có thì mặc định là /.
    let path_and_query = req
        .uri()
        .path_and_query()
        .map(|pq| pq.as_str())
        .unwrap_or("/");

    //Ghép địa chỉ backend với đường dẫn gốc thành URL đích hoàn chỉnh ([http://127.0.0.1:9001/api/users?page=2]
    let target_url = format!("{}{}", state.upstream_url, path_and_query);

    // Copy headers (bỏ qua header `host` để tránh xung đột với upstream)
    //Khởi tạo bộ dựng request mới bằng reqwest.
    let mut req_builder = state.client.request(method, &target_url);
    for (name, value) in req.headers() { //Duyệt qua toàn bộ header mà client gửi lên.
        if name != axum::http::header::HOST { //Lọc bỏ header Host cũ (127.0.0.1:8080) để reqwest tự điền Host mới của backend (127.0.0.1:9001), tránh bị backend từ chối.
            req_builder = req_builder.header(name, value); //Gắn từng header hợp lệ vào request sắp gửi đi.
        }
    }

    // Đọc body request (giới hạn 10MB)
    let body_bytes = match to_bytes(req.into_body(), 10 * 1024 * 1024).await { //to_bytes(req.into_body(), 10 * 1024 * 1024).await: Đọc toàn bộ body của request gốc vào RAM với giới hạn tối đa 10 MB để chống tràn bộ nhớ.
        Ok(b) => b,
        Err(_) => return (StatusCode::PAYLOAD_TOO_LARGE, "Body qua lon").into_response(), //Nếu body vượt quá 10 MB, dừng ngay và trả về lỗi 413 Payload Too Large
    };
    //Nếu request có dữ liệu body (như POST JSON) thì đính kèm vào request gửi đi.
    if !body_bytes.is_empty() {
        req_builder = req_builder.body(body_bytes);
    }

    // Gửi request sang upstream
    //Gửi request sang backend và chờ phản hồi bất đồng bộ.
    let upstream_resp = match req_builder.send().await {
        Ok(resp) => resp,
        //Nếu backend sập hoặc không kết nối được, trả về lỗi 502 Bad Gateway.
        Err(e) => {
            return (
                StatusCode::BAD_GATEWAY,
                format!("Upstream khong phan hoi: {}", e),
            )
                .into_response();
        }
    };

    // Dựng lại Response trả về cho client
    //Lấy mã trạng thái HTTP mà backend trả về.
    let status = upstream_resp.status();
    //Bắt đầu dựng lại HTTP Response để trả về cho client.
    let mut resp_builder = Response::builder().status(status);
    //Copy toàn bộ header từ phản hồi của backend sang Response mới.
    for (name, value) in upstream_resp.headers() {
        resp_builder = resp_builder.header(name, value); //
    }
    // Gắn thêm header đánh dấu đã đi qua Gateway
    //Chèn thêm header đánh dấu request này đã đi qua Gateway.
    resp_builder = resp_builder.header(
        HeaderName::from_static("x-powered-by"),
        HeaderValue::from_static("mini-gateway-rust"),
    );

    //Đọc phần thân phản hồi từ backend; nếu đọc lỗi thì lấy mảng byte rỗng.
    let resp_bytes = upstream_resp.bytes().await.unwrap_or_default();
    resp_builder
        .body(Body::from(resp_bytes)) //Đóng gói thành Response hoàn chỉnh trả về client; nếu dựng thất bại thì trả lỗi 500 Internal Server Error.
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

/// Server backend giả lập chạy ở cổng 9001 để test
async fn run_mock_backend() {
    let app = Router::new().fallback(|req: Request| async move { //Tạo một router hứng mọi đường dẫn và mọi method gửi tới cổng 9001.
        let info = format!( //Tạo chuỗi văn bản xác nhận backend đã nhận đúng method và đường dẫn.
            "[Backend 9001] Nhan {} tai {}\n",
            req.method(),
            req.uri()
        );
        (StatusCode::OK, info) //Trả về mã 200 OK kèm chuỗi xác nhận.
    });

    //Mở cổng TCP 9001 trên máy cục bộ.
    let listener = TcpListener::bind("127.0.0.1:9001").await.unwrap();
    println!("Mock Backend dang chay tai http://127.0.0.1:9001");
    axum::serve(listener, app).await.unwrap(); //Chạy server Axum để bắt đầu lắng nghe request trên cổng 9001.
}

//Macro khởi tạo async runtime của Tokio để hàm main dùng được async/await.
#[tokio::main]
async fn main() {
    // Bật Mock Backend chạy ngầm ở cổng 9001
    tokio::spawn(run_mock_backend()); //Đẩy backend giả lập chạy song song ở một task nền, không chặn luồng khởi động Gateway bên dưới.

    //Tạo đối tượng GatewayState chứa HTTP Client và URL đích [http://127.0.0.1:9001](http://127.0.0.1:9001)
    let state = GatewayState {
        client: Client::new(),
        upstream_url: Arc::new("http://127.0.0.1:9001".to_string()),
    };

    // Mọi đường dẫn đều đi qua `proxy_handler`
    //Tạo router cho Gateway, mọi đường dẫn đều đi qua proxy_handler và được cấp state dùng chung.
    let app = Router::new().fallback(proxy_handler).with_state(state);

    let listener = TcpListener::bind("127.0.0.1:3000").await.unwrap(); //Mở cổng TCP 3000 cho Gateway.
    println!("Mini Gateway dang chay tai http://127.0.0.1:3000 -> http://127.0.0.1:9001");
    axum::serve(listener, app).await.unwrap(); //Chạy vòng lặp phục vụ chính của Gateway cho đến khi bạn dừng chương trình
}

// 4. Chạy và kiểm tra
// Mở terminal thứ nhất để chạy Gateway:

// PowerShell


// cargo run
// Mở terminal thứ hai gửi request thử qua PowerShell:

// PowerShell


// curl.exe -i http://127.0.0.1:8080/api/users?page=2
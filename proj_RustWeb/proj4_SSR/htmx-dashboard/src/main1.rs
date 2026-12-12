use askama::Template; // Trait giúp struct tự render ra chuỗi HTML
use axum::{response::Html, routing::get, Router};

struct NodeInfo {
    // Dữ liệu 1 dòng trong bảng Dashboard
    name: String, // Tên máy / dịch vụ
    online: bool, // Trạng thái hoạt động
    cpu: u8,      // Mức sử dụng CPU (%)
}

#[derive(Template)] // Macro tự đọc file templates/index.html lúc biên dịch
#[template(path = "index.html")] // Đường dẫn tương đối tính từ thư mục templates/
struct DashboardTemplate {
    title: String,        // Khớp với {{ title }} trong index.html
    nodes: Vec<NodeInfo>, // Khớp với {% for node in nodes %} trong index.html
}

async fn index() -> Html<String> {  // Handler trả về trang HTML hoàn chỉnh
    let page = DashboardTemplate {
        title: "Rust HTMX Dashboard - Buoc 1".to_string(),
        nodes: vec![
            NodeInfo { name: "worker-win-01".into(), online: true, cpu: 24 },
            NodeInfo { name: "worker-linux-02".into(), online: true, cpu: 61 },
            NodeInfo { name: "edge-esp32-03".into(), online: false, cpu: 0 },
        ],
    };
    Html(page.render().unwrap())    // Render template thành String rồi bọc trong phản hồi HTML
}

#[tokio::main]
async fn main() {
    let app = Router::new().route("/", get(index)); // Gắn route GET /

    let listener = tokio::net::TcpListener::bind("127.0.0.1:8090")
        .await
        .unwrap();
    println!("Dashboard dang chay tai http://127.0.0.1:8090");
    axum::serve(listener, app).await.unwrap();
}

// 5. Chạy và kiểm tra
// PowerShell


// cargo run
// Mở trình duyệt tại [http://127.0.0.1:8090](http://127.0.0.1:8090) để xem bảng danh sách 3 node được Rust render trực tiếp]
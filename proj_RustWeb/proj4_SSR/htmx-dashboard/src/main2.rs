// Sang Bước 2: Gắn HTMX để thêm và xóa node ngay trên trang không cần F5.

// Cơ chế của HTMX rất gọn: thay vì trả về JSON rồi tự viết JavaScript nối chuỗi HTML, server Rust sẽ render riêng đoạn <tr>...</tr> (partial template) rồi trả về; HTMX tự nhét đoạn HTML đó vào đúng thẻ <tbody id="node-rows">.

use askama::Template;
use axum::{
    extract::{Form, Path, State}, // [M] Đọc Form, tham số URL {id} và State dùng chung
    response::Html,
    routing::{delete, get, post}, // [M] Thêm phương thức POST và DELETE
    Router,
};
use serde::Deserialize; // [M] Giải mã dữ liệu Form
use std::sync::{Arc, Mutex}; // [M] Chia sẻ trạng thái an toàn giữa các request

#[derive(Clone)] // [M] Cho phép clone danh sách để đưa vào Template
struct NodeInfo {
    id: usize, // [M] Mã định danh duy nhất để xóa đúng node
    name: String,
    online: bool,
    cpu: u8,
}

struct AppState {
    // [M] Trạng thái lưu trong RAM của server
    next_id: usize, // [M] Bộ đếm tự tăng cho ID node mới
    nodes: Vec<NodeInfo>,
}

type SharedState = Arc<Mutex<AppState>>; // [M] Kiểu rút gọn cho State của axum

#[derive(Deserialize)] // [M] Khớp với <input name="name"> trong form HTML
struct AddNodeForm {
    name: String,
}

#[derive(Template)]
#[template(path = "index.html")]
struct DashboardTemplate {
    title: String,
    nodes: Vec<NodeInfo>,
}

#[derive(Template)] // [M] Template chỉ render riêng các dòng <tr>
#[template(path = "rows.html")]
struct RowsTemplate {
    nodes: Vec<NodeInfo>,
}

async fn index(State(state): State<SharedState>) -> Html<String> { // [M] Lấy danh sách node từ State
    let nodes = state.lock().unwrap().nodes.clone();               // [M] Khóa Mutex để đọc an toàn
    let page = DashboardTemplate {
        title: "Rust HTMX Dashboard - Buoc 2".to_string(),
        nodes,
    };
    Html(page.render().unwrap())
}

async fn add_node(                                 // [M] Xử lý POST /nodes -> trả về HTML các dòng mới
    State(state): State<SharedState>,
    Form(form): Form<AddNodeForm>,
) -> Html<String> {
    let mut app = state.lock().unwrap();
    let id = app.next_id;
    app.next_id += 1;
    app.nodes.push(NodeInfo {
        id,
        name: form.name.trim().to_string(),
        online: true,
        cpu: ((id * 17) % 85 + 5) as u8,           // [M] Giả lập mức CPU ban đầu
    });
    let tpl = RowsTemplate { nodes: app.nodes.clone() };
    Html(tpl.render().unwrap())
}

async fn delete_node(                              // [M] Xử lý DELETE /nodes/{id} -> trả về HTML bảng còn lại
    State(state): State<SharedState>,
    Path(id): Path<usize>,
) -> Html<String> {
    let mut app = state.lock().unwrap();
    app.nodes.retain(|n| n.id != id);              // [M] Giữ lại các node có ID khác ID cần xóa
    let tpl = RowsTemplate { nodes: app.nodes.clone() };
    Html(tpl.render().unwrap())
}

#[tokio::main]
async fn main() {
    let state = Arc::new(Mutex::new(AppState {     // [M] Khởi tạo dữ liệu mẫu trong State
        next_id: 4,
        nodes: vec![
            NodeInfo { id: 1, name: "worker-win-01".into(), online: true, cpu: 24 },
            NodeInfo { id: 2, name: "worker-linux-02".into(), online: true, cpu: 61 },
            NodeInfo { id: 3, name: "edge-esp32-03".into(), online: false, cpu: 0 },
        ],
    }));

    let app = Router::new()
        .route("/", get(index))
        .route("/nodes", post(add_node))           // [M] Route thêm node
        .route("/nodes/{id}", delete(delete_node)) // [M] Route xóa node (axum 0.8 dùng cú pháp {id})
        .with_state(state);                        // [M] Gắn State dùng chung vào Router

    let listener = tokio::net::TcpListener::bind("127.0.0.1:8090")
        .await
        .unwrap();
    println!("Dashboard dang chay tai http://127.0.0.1:8090");
    axum::serve(listener, app).await.unwrap();
}

// 5. Chạy và kiểm tra
// Bấm Ctrl + C tắt server cũ rồi chạy lại:

// PowerShell


// cargo run
// Mở [http://127.0.0.1:8090](http://127.0.0.1:8090), nhập tên một node mới rồi bấm Them Node, sau đó bấm Xoa — bảng sẽ cập nhật tức thì mà thanh tải trang không hề xoay.

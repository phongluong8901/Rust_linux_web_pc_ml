// Sang Bước 3 (bước cuối của htmx-dashboard): Tự động cập nhật CPU realtime mỗi 2 giây bằng hx-trigger="every 2s".

// Ta chạy thêm một tác vụ nền (tokio::spawn) trong Rust để liên tục cập nhật thông số CPU giả lập cho các node đang ONLINE, và gắn đúng 2 thuộc tính HTMX vào <tbody> để trình duyệt tự kéo bảng mới về mỗi 2 giây mà không cần viết dòng JS nào.

use askama::Template;
use axum::{
    extract::{Form, Path, State},
    response::Html,
    routing::{delete, get, post},
    Router,
};
use serde::Deserialize;
use std::sync::{Arc, Mutex};
use std::time::Duration;                           // [M] Định nghĩa khoảng thời gian ngủ 2 giây

#[derive(Clone)]
struct NodeInfo {
    id: usize,
    name: String,
    online: bool,
    cpu: u8,
}

struct AppState {
    next_id: usize,
    nodes: Vec<NodeInfo>,
}

type SharedState = Arc<Mutex<AppState>>;

#[derive(Deserialize)]
struct AddNodeForm {
    name: String,
}

#[derive(Template)]
#[template(path = "index.html")]
struct DashboardTemplate {
    title: String,
    nodes: Vec<NodeInfo>,
}

#[derive(Template)]
#[template(path = "rows.html")]
struct RowsTemplate {
    nodes: Vec<NodeInfo>,
}

async fn index(State(state): State<SharedState>) -> Html<String> {
    let nodes = state.lock().unwrap().nodes.clone();
    let page = DashboardTemplate {
        title: "Rust HTMX Dashboard - Realtime".to_string(), // [M] Cập nhật tiêu đề bước 3
        nodes,
    };
    Html(page.render().unwrap())
}

async fn get_rows(State(state): State<SharedState>) -> Html<String> { // [M] Handler trả riêng các dòng <tr> cho HTMX poll mỗi 2s
    let nodes = state.lock().unwrap().nodes.clone();                  // [M] Đọc danh sách node mới nhất từ State
    let tpl = RowsTemplate { nodes };
    Html(tpl.render().unwrap())
}

async fn add_node(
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
        cpu: ((id * 17) % 85 + 5) as u8,
    });
    let tpl = RowsTemplate { nodes: app.nodes.clone() };
    Html(tpl.render().unwrap())
}

async fn delete_node(
    State(state): State<SharedState>,
    Path(id): Path<usize>,
) -> Html<String> {
    let mut app = state.lock().unwrap();
    app.nodes.retain(|n| n.id != id);
    let tpl = RowsTemplate { nodes: app.nodes.clone() };
    Html(tpl.render().unwrap())
}

#[tokio::main]
async fn main() {
    let state = Arc::new(Mutex::new(AppState {
        next_id: 4,
        nodes: vec![
            NodeInfo { id: 1, name: "worker-win-01".into(), online: true, cpu: 24 },
            NodeInfo { id: 2, name: "worker-linux-02".into(), online: true, cpu: 61 },
            NodeInfo { id: 3, name: "edge-esp32-03".into(), online: false, cpu: 0 },
        ],
    }));

    let bg_state = Arc::clone(&state);             // [M] Tạo bản sao con trỏ Arc để đưa vào luồng nền
    tokio::spawn(async move {                      // [M] Chạy tác vụ nền song song với HTTP server
        let mut tick: usize = 0;                   // [M] Bộ đếm nhịp để tạo biến thiên CPU
        loop {
            tokio::time::sleep(Duration::from_secs(2)).await; // [M] Chờ 2 giây mỗi nhịp
            tick = tick.wrapping_add(1);
            let mut app = bg_state.lock().unwrap();
            for node in app.nodes.iter_mut() {
                if node.online {                   // [M] Chỉ cập nhật CPU cho các node đang ONLINE
                    let delta = ((tick * 13 + node.id * 7) % 21) as i16 - 10; // [M] Dao động từ -10 đến +10%
                    node.cpu = (node.cpu as i16 + delta).clamp(5, 98) as u8;  // [M] Giữ CPU trong khoảng 5%..98%
                }
            }
        }
    });

    let app = Router::new()
        .route("/", get(index))
        .route("/nodes/rows", get(get_rows))       // [M] Route phục vụ HTMX tự động làm mới bảng
        .route("/nodes", post(add_node))
        .route("/nodes/{id}", delete(delete_node))
        .with_state(state);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:8090")
        .await
        .unwrap();
    println!("Dashboard dang chay tai http://127.0.0.1:8090");
    axum::serve(listener, app).await.unwrap();
}

// 3. Chạy và kiểm tra
// Bấm Ctrl + C tắt server cũ rồi chạy lại:

// PowerShell


// cargo run
// Mở [http://127.0.0.1:8090](http://127.0.0.1:8090), để nguyên trang khoảng 4–6 giây bạn sẽ thấy cột CPU (%) của các node ONLINE tự nhảy số liên tục mỗi 2 giây. Mở thêm tab Network (F12) sẽ thấy HTMX tự gửi GET /nodes/rows định kỳ và nhận về đúng vài dòng <tr> siêu nhẹ.

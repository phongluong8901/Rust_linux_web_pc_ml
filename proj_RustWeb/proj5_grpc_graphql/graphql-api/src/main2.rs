// Sang Bước 2: Thêm Mutation (addNode, toggleNode, deleteNode) lưu dữ liệu thật trong RAM bằng Arc<Mutex<AppState>> và truyền vào GraphQL qua Schema::build(...).data(state).

use async_graphql::{
    http::GraphiQLSource,
    Context,
    EmptySubscription,
    Object,
    Schema,
    SimpleObject, // [M] Thêm Context để đọc State dùng chung
};
use axum::{
    extract::State,
    response::Html,
    routing::{get, post},
    Json, Router,
};
use std::sync::{Arc, Mutex}; // [M] Chia sẻ State an toàn giữa các request

#[derive(SimpleObject, Clone)]
struct Node {
    id: usize,
    name: String,
    online: bool,
    cpu: u8,
}

struct AppState {
    // [M] Trạng thái lưu trong RAM thay cho dữ liệu cứng
    next_id: usize,
    nodes: Vec<Node>,
}

type SharedState = Arc<Mutex<AppState>>; // [M] Kiểu rút gọn để nhúng vào Schema

struct QueryRoot;

#[Object]
impl QueryRoot {
    async fn nodes(&self, ctx: &Context<'_>) -> Vec<Node> { // [M] Lấy danh sách node từ Context
        let state = ctx.data::<SharedState>().unwrap();
        state.lock().unwrap().nodes.clone()
    }

    async fn node(&self, ctx: &Context<'_>, id: usize) -> Option<Node> { // [M] Tìm node theo id từ Context
        let state = ctx.data::<SharedState>().unwrap();
        state.lock().unwrap().nodes.iter().find(|n| n.id == id).cloned()
    }
}

struct MutationRoot; // [M] Nơi định nghĩa các thao tác ghi/sửa/xóa dữ liệu

#[Object]
impl MutationRoot {
    async fn add_node(&self, ctx: &Context<'_>, name: String) -> Node { // [M] Thêm node mới và trả về node vừa tạo
        let state = ctx.data::<SharedState>().unwrap();
        let mut app = state.lock().unwrap();
        let id = app.next_id;
        app.next_id += 1;
        let node = Node {
            id,
            name: name.trim().to_string(),
            online: true,
            cpu: ((id * 19) % 80 + 10) as u8,
        };
        app.nodes.push(node.clone());
        node
    }

    async fn toggle_node(&self, ctx: &Context<'_>, id: usize) -> Option<Node> { // [M] Đổi trạng thái online <-> offline
        let state = ctx.data::<SharedState>().unwrap();
        let mut app = state.lock().unwrap();
        if let Some(n) = app.nodes.iter_mut().find(|n| n.id == id) {
            n.online = !n.online;
            n.cpu = if n.online { 35 } else { 0 };
            return Some(n.clone());
        }
        None
    }

    async fn delete_node(&self, ctx: &Context<'_>, id: usize) -> bool { // [M] Xóa node theo id, trả true nếu xóa thành công
        let state = ctx.data::<SharedState>().unwrap();
        let mut app = state.lock().unwrap();
        let before = app.nodes.len();
        app.nodes.retain(|n| n.id != id);
        app.nodes.len() < before
    }
}

type AppSchema = Schema<QueryRoot, MutationRoot, EmptySubscription>; // [M] Thay EmptyMutation bằng MutationRoot

async fn graphiql() -> Html<String> {
    Html(GraphiQLSource::build().endpoint("/graphql").finish())
}

async fn graphql_handler(
    State(schema): State<AppSchema>,
    Json(req): Json<async_graphql::Request>,
) -> Json<async_graphql::Response> {
    Json(schema.execute(req).await)
}

#[tokio::main]
async fn main() {
    let state: SharedState = Arc::new(Mutex::new(AppState { // [M] Khởi tạo dữ liệu mẫu trong State
        next_id: 4,
        nodes: vec![
            Node { id: 1, name: "worker-win-01".into(), online: true, cpu: 28 },
            Node { id: 2, name: "worker-linux-02".into(), online: true, cpu: 64 },
            Node { id: 3, name: "edge-esp32-03".into(), online: false, cpu: 0 },
        ],
    }));

    let schema = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
        .data(state) // [M] Nhúng State vào GraphQL Schema để các Resolver gọi ctx.data()
        .finish();

    let app = Router::new()
        .route("/", get(graphiql))
        .route("/graphql", post(graphql_handler))
        .with_state(schema);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:8095")
        .await
        .unwrap();
    println!("GraphiQL dang chay tai http://127.0.0.1:8095");
    axum::serve(listener, app).await.unwrap();
}

// 2. Chạy và test Mutation trên GraphiQL
// Bấm Ctrl + C tắt server cũ rồi chạy lại:

// PowerShell


// cargo run
// Mở [http://127.0.0.1:8095](http://127.0.0.1:8095), chạy thử đoạn Mutation thêm, bật/tắt và xóa node:

// GraphQL


// mutation {
//   addNode(name: "worker-pi-04") {
//     id
//     name
//     online
//     cpu
//   }
//   toggleNode(id: 3) {
//     id
//     online
//     cpu
//   }
//   deleteNode(id: 1)
// }
// Sau đó chạy lại query { nodes { id name online cpu } } để xác nhận dữ liệu đã thay đổi.
// Sang Bước 3 (bước cuối của graphql-api): Nested Resolver (node -> tasks).

// // Đây là điểm mạnh nhất của GraphQL so với REST: thay vì phải gọi GET /nodes rồi lặp gọi tiếp GET /nodes/1/tasks, GET /nodes/2/tasks..., ta gắn #[graphql(complex)] lên Node để chỉ khi nào Client hỏi trường tasks, server mới chạy resolver kéo danh sách task của node đó về trong đúng 1 request.

use async_graphql::{
    http::GraphiQLSource,
    ComplexObject,
    Context,
    EmptySubscription,
    Object,
    Schema,
    SimpleObject, // [M] Thêm ComplexObject để mở rộng resolver lồng nhau cho SimpleObject
};
use axum::{
    extract::State,
    response::Html,
    routing::{get, post},
    Json, Router,
};
use std::sync::{Arc, Mutex};


#[derive(SimpleObject, Clone)]
#[graphql(complex)] // [M] Báo cho async-graphql biết struct Node có thêm resolver ở khối #[ComplexObject]
struct Node {
    id: usize,
    name: String,
    online: bool,
    cpu: u8,
}

#[derive(SimpleObject, Clone)] // [M] Struct Task thuộc về 1 Node (liên kết qua node_id)
struct Task {
    id: usize,
    node_id: usize,
    title: String,
    done: bool,
}

#[ComplexObject] // [M] Khối resolver lồng nhau: chỉ chạy khi Client yêu cầu trường "tasks" trong query
impl Node {
    async fn tasks(&self, ctx: &Context<'_>) -> Vec<Task> { // [M] Lấy toàn bộ task thuộc node hiện tại (self.id)
        let state = ctx.data::<SharedState>().unwrap();
        state
            .lock()
            .unwrap()
            .tasks
            .iter()
            .filter(|t| t.node_id == self.id)
            .cloned()
            .collect()
    }
}

struct AppState {
    next_id: usize,
    next_task_id: usize, // [M] Bộ đếm tự tăng ID cho Task
    nodes: Vec<Node>,
    tasks: Vec<Task>,    // [M] Danh sách Task lưu trong RAM
}

type SharedState = Arc<Mutex<AppState>>;

struct QueryRoot;

#[Object]
impl QueryRoot {
    async fn nodes(&self, ctx: &Context<'_>) -> Vec<Node> {
        let state = ctx.data::<SharedState>().unwrap();
        state.lock().unwrap().nodes.clone()
    }

    async fn node(&self, ctx: &Context<'_>, id: usize) -> Option<Node> {
        let state = ctx.data::<SharedState>().unwrap();
        state.lock().unwrap().nodes.iter().find(|n| n.id == id).cloned()
    }
}

struct MutationRoot;

#[Object]
impl MutationRoot {
    async fn add_node(&self, ctx: &Context<'_>, name: String) -> Node {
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

    async fn add_task(&self, ctx: &Context<'_>, node_id: usize, title: String) -> Task { // [M] Giao thêm task mới cho 1 node
        let state = ctx.data::<SharedState>().unwrap();
        let mut app = state.lock().unwrap();
        let id = app.next_task_id;
        app.next_task_id += 1;
        let task = Task {
            id,
            node_id,
            title: title.trim().to_string(),
            done: false,
        };
        app.tasks.push(task.clone());
        task
    }

    async fn toggle_node(&self, ctx: &Context<'_>, id: usize) -> Option<Node> {
        let state = ctx.data::<SharedState>().unwrap();
        let mut app = state.lock().unwrap();
        if let Some(n) = app.nodes.iter_mut().find(|n| n.id == id) {
            n.online = !n.online;
            n.cpu = if n.online { 35 } else { 0 };
            return Some(n.clone());
        }
        None
    }

    async fn delete_node(&self, ctx: &Context<'_>, id: usize) -> bool {
        let state = ctx.data::<SharedState>().unwrap();
        let mut app = state.lock().unwrap();
        let before = app.nodes.len();
        app.nodes.retain(|n| n.id != id);
        app.tasks.retain(|t| t.node_id != id); // [M] Xóa luôn các task thuộc node đã xóa
        app.nodes.len() < before
    }
}

type AppSchema = Schema<QueryRoot, MutationRoot, EmptySubscription>;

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
    let state: SharedState = Arc::new(Mutex::new(AppState {
        next_id: 4,
        next_task_id: 4, // [M] ID tiếp theo cho task mới
        nodes: vec![
            Node { id: 1, name: "worker-win-01".into(), online: true, cpu: 28 },
            Node { id: 2, name: "worker-linux-02".into(), online: true, cpu: 64 },
            Node { id: 3, name: "edge-esp32-03".into(), online: false, cpu: 0 },
        ],
        tasks: vec![ // [M] Dữ liệu task mẫu gắn sẵn vào node 1 và node 2
            Task { id: 1, node_id: 1, title: "Quet o cung".into(), done: true },
            Task { id: 2, node_id: 1, title: "Dong bo log len server".into(), done: false },
            Task { id: 3, node_id: 2, title: "Train model QLoRA".into(), done: false },
        ],
    }));

    let schema = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
        .data(state)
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

// 2. Chạy và test truy vấn lồng nhau trên GraphiQL
// Bấm Ctrl + C tắt server cũ rồi chạy lại:

// PowerShell


// cargo run
// Mở [http://127.0.0.1:8095](http://127.0.0.1:8095), chạy thử truy vấn lấy toàn bộ Node kèm danh sách Task con của từng Node trong 1 lần gọi duy nhất:

// GraphQL


// query {
//   nodes {
//     id
//     name
//     online
//     tasks {
//       id
//       title
//       done
//     }
//   }
// }
// Thử giao thêm task mới cho nodeId: 2 rồi chạy lại query trên để kiểm tra:

// GraphQL


// mutation {
//   addTask(nodeId: 2, title: "Backup SQLite") {
//     id
//     nodeId
//     title
//     done
//   }
// }
// Xong bước này là bạn đã hoàn thành trọn bộ lộ trình từ WASM (wasm-studio, wasm-astar) → Full-stack Web (htmx-dashboard, leptos-app) → gRPC (grpc-worker-hub) → GraphQL (graphql-api).

use async_graphql::{
    http::GraphiQLSource,                        // Tự sinh giao diện HTML GraphiQL để test truy vấn
    EmptyMutation, EmptySubscription, Object, Schema, SimpleObject,
};
use axum::{
    extract::State,
    response::Html,
    routing::{get, post},
    Json, Router,
};

#[derive(SimpleObject, Clone)]                   // Tự động biến struct thành kiểu Object trong GraphQL Schema
struct Node {
    id: usize,
    name: String,
    online: bool,
    cpu: u8,
}

fn sample_nodes() -> Vec<Node> {                 // [M] Tách dữ liệu mẫu ra hàm thường ngoài #[Object]
    vec![
        Node { id: 1, name: "worker-win-01".into(), online: true, cpu: 28 },
        Node { id: 2, name: "worker-linux-02".into(), online: true, cpu: 64 },
        Node { id: 3, name: "edge-esp32-03".into(), online: false, cpu: 0 },
    ]
}

struct QueryRoot;                                // Nơi định nghĩa tất cả các truy vấn đọc dữ liệu (Query)

#[Object]                                        // Macro biến các hàm async thành trường truy vấn GraphQL
impl QueryRoot {
    async fn nodes(&self) -> Vec<Node> {         // Truy vấn lấy toàn bộ danh sách node
        sample_nodes()                           // [M] Gọi hàm thường thay vì gọi chéo trong #[Object]
    }

    async fn node(&self, id: usize) -> Option<Node> { // Truy vấn tìm 1 node theo id (trả null nếu không thấy)
        sample_nodes().into_iter().find(|n| n.id == id) // [M] Tìm theo id từ hàm thường
    }
}

type AppSchema = Schema<QueryRoot, EmptyMutation, EmptySubscription>; // Kiểu Schema tổng của ứng dụng

async fn graphiql() -> Html<String> {            // GET / -> trả về giao diện GraphiQL
    Html(GraphiQLSource::build().endpoint("/graphql").finish())
}

async fn graphql_handler(                        // POST /graphql -> nhận truy vấn GraphQL và trả JSON kết quả
    State(schema): State<AppSchema>,
    Json(req): Json<async_graphql::Request>,
) -> Json<async_graphql::Response> {
    Json(schema.execute(req).await)              // Thực thi truy vấn trên Schema
}

#[tokio::main]
async fn main() {
    let schema = Schema::build(QueryRoot, EmptyMutation, EmptySubscription).finish();

    let app = Router::new()
        .route("/", get(graphiql))               // Mở trình duyệt tại đây để gõ query
        .route("/graphql", post(graphql_handler)) // Endpoint duy nhất cho mọi truy vấn GraphQL
        .with_state(schema);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:8095")
        .await
        .unwrap();
    println!("GraphiQL dang chay tai http://127.0.0.1:8095");
    axum::serve(listener, app).await.unwrap();
}

// . Chạy và kiểm tra
// PowerShell


// cargo run
// Mở trình duyệt tại [http://127.0.0.1:8095](http://127.0.0.1:8095), dán đoạn truy vấn sau vào ô bên trái rồi bấm nút Play (▶):

// GraphQL


// query {
//   nodes {
//     id
//     name
//   }
//   node(id: 2) {
//     name
//     cpu
//     online
//   }
// }
// Bạn sẽ thấy trong cùng 1 request, nodes chỉ trả về đúng id và name (bỏ qua cpu, online), còn node(id: 2) trả về name, cpu, online
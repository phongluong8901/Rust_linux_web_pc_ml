use axum::{
    extract::{Path, State},
    routing::{delete, get, post},
    Json, Router,
};
use leptos_app::{CreateNodeReq, NodeItem}; // [M] Nhập trực tiếp struct dùng chung từ src/lib.rs
use std::sync::{Arc, Mutex};

struct AppState {
    next_id: usize,
    nodes: Vec<NodeItem>,
}

type SharedState = Arc<Mutex<AppState>>;

async fn list_nodes(State(state): State<SharedState>) -> Json<Vec<NodeItem>> { // [M] GET /api/nodes
    Json(state.lock().unwrap().nodes.clone())
}

async fn add_node( // [M] POST /api/nodes
    State(state): State<SharedState>,
    Json(req): Json<CreateNodeReq>,
) -> Json<Vec<NodeItem>> {
    let mut app = state.lock().unwrap();
    let id = app.next_id;
    app.next_id += 1;
    app.nodes.push(NodeItem {
        id,
        name: req.name.trim().to_string(),
        online: true,
    });
    Json(app.nodes.clone())
}

async fn toggle_node( // [M] POST /api/nodes/{id}/toggle
    State(state): State<SharedState>,
    Path(id): Path<usize>,
) -> Json<Vec<NodeItem>> {
    let mut app = state.lock().unwrap();
    if let Some(n) = app.nodes.iter_mut().find(|n| n.id == id) {
        n.online = !n.online;
    }
    Json(app.nodes.clone())
}

async fn delete_node( // [M] DELETE /api/nodes/{id}
    State(state): State<SharedState>,
    Path(id): Path<usize>,
) -> Json<Vec<NodeItem>> {
    let mut app = state.lock().unwrap();
    app.nodes.retain(|n| n.id != id);
    Json(app.nodes.clone())
}

#[tokio::main]
async fn main() {
    let state = Arc::new(Mutex::new(AppState {
        next_id: 4,
        nodes: vec![
            NodeItem { id: 1, name: "worker-win-01".into(), online: true },
            NodeItem { id: 2, name: "worker-linux-02".into(), online: true },
            NodeItem { id: 3, name: "edge-esp32-03".into(), online: false },
        ],
    }));

    let app = Router::new()
        .route("/api/nodes", get(list_nodes).post(add_node))
        .route("/api/nodes/{id}/toggle", post(toggle_node))
        .route("/api/nodes/{id}", delete(delete_node))
        .with_state(state);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:8092").await.unwrap();
    println!("Backend Axum dang chay tai http://127.0.0.1:8092");
    axum::serve(listener, app).await.unwrap();
}
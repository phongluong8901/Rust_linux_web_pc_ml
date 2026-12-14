use axum::{
    body::Bytes,
    extract::Request,
    routing::any,
    Router,
};

async fn echo_handler(req: Request) -> String {
    let method = req.method().clone();
    let uri = req.uri().clone();
    let body_bytes: Bytes = axum::body::to_bytes(req.into_body(), 1024 * 1024)
        .await
        .unwrap_or_default();
    let body_str = String::from_utf8_lossy(&body_bytes);

    println!("[Backend :13001] Nhan {} {} | body='{}'", method, uri, body_str);
    format!(
        "[Backend :13001] Xu ly thanh cong!\nMethod: {method}\nURI: {uri}\nBody: {body_str}\n"
    )
}

#[tokio::main]
async fn main() {
    let app = Router::new().fallback(any(echo_handler));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:13001")
        .await
        .unwrap();
    println!("[Backend] Web App noi bo dang chay tai http://127.0.0.1:13001");
    axum::serve(listener, app).await.unwrap();
}
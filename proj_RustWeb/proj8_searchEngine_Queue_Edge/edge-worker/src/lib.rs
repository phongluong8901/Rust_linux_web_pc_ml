use worker::*;

// Entry-point duy nhất của Edge Worker: mọi HTTP request đi vào đều qua hàm này
#[event(fetch)]
async fn fetch(req: Request, env: Env, _ctx: Context) -> Result<Response> {
    // Khởi tạo Router giống Axum nhưng chạy hoàn toàn trong WebAssembly
    let router = Router::new();

    router
        // GET / -> Trả về lời chào từ Edge Node
        .get("/", |_, _| {
            Response::ok("Xin chao tu Rust Edge Worker (WebAssembly)!\n")
        })
        // GET /ping -> Trả về JSON kiểm tra sức khỏe & thời gian phản hồi
        .get("/ping", |req, _| {
            let url = req.url()?.to_string();
            Response::from_json(&serde_json::json!({
                "status": "ok",
                "runtime": "Cloudflare Workers (WASM)",
                "url": url
            }))
        })
        .run(req, env)
        .await
}

// 6. Chạy và kiểm tra trên máy cục bộ
// Cửa sổ 1 (biên dịch Rust → .wasm và bật Edge Server giả lập ở cổng 8787):

// PowerShell


// npx wrangler dev --port 8787
// (Lần đầu npx sẽ hỏi tải wrangler, bấm y là xong; lần đầu biên dịch .wasm mất khoảng 15–30s.)

// Cửa sổ 2 (Test gọi vào Edge Worker):

// PowerShell


// curl.exe "http://127.0.0.1:8787/"
// curl.exe "http://127.0.0.1:8787/ping"
// Nếu cửa sổ 2 in ra Xin chao tu Rust Edge Worker (WebAssembly)! và JSON {"status":"ok",...} thì môi trường WASM Edge đã sẵn sàng.

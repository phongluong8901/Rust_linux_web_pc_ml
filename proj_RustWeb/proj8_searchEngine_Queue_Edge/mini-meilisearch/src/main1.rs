// --- 1. IMPORT CÁC THƯ VIỆN CẦN THIẾT ---
use axum::{
    extract::{Query, State}, // Query: lấy tham số ?q=... trên URL; State: lấy dữ liệu dùng chung của server
    http::StatusCode,        // Các mã lỗi HTTP (400 Bad Request, 500 Internal Server Error...)
    routing::{get, post},    // Khai báo route GET và POST
    Json,
    Router, // Json: parse/trả về JSON; Router: bộ định tuyến URL
};
use serde::{Deserialize, Serialize}; // Deserialize: JSON -> Struct; Serialize: Struct -> JSON
use std::sync::{Arc, Mutex}; // Arc: chia sẻ dữ liệu giữa nhiều task; Mutex: khóa để chỉ 1 luồng ghi tại 1 thời điểm
use std::time::Instant; // Đồng hồ bấm giờ chính xác để đo thời gian tìm kiếm (ms)
use tantivy::{
    collector::TopDocs,       // Bộ thu thập lấy ra N kết quả có điểm cao nhất
    directory::MmapDirectory, // Cơ chế đọc/ghi chỉ mục trực tiếp trên ổ đĩa bằng Memory-Mapped File (cực nhanh)
    doc,                      // Macro tạo nhanh 1 tài liệu Tantivy (doc!(field => value))
    query::QueryParser, // Bộ phân tích chuỗi tìm kiếm của người dùng thành câu truy vấn Tantivy
    schema::{
        Field,
        Schema,
        Value, // Field: 1 cột dữ liệu; Schema: cấu trúc bảng; Value: lấy giá trị thực từ kết quả
        STORED,
        STRING,
        TEXT, // Cờ cấu hình cột: TEXT (tách từ để tìm), STRING (giữ nguyên chuỗi), STORED (lưu lại để hiển thị)
    },
    Index,
    IndexReader,
    IndexWriter, // Index: kho chỉ mục; Reader: đọc/tìm kiếm; Writer: ghi/cập nhật chỉ mục
    ReloadPolicy,
    TantivyDocument, // ReloadPolicy: cơ chế làm mới dữ liệu khi có doc mới; TantivyDocument: kiểu dữ liệu 1 bản ghi trả về
};

// --- 2. CÁC STRUCT DỮ LIỆU & TRẠNG THÁI SERVER ---

// Dữ liệu dùng chung cho toàn bộ các route Axum
struct SearchState {
    index: Index,               // Kho chỉ mục chính của Tantivy
    reader: IndexReader, // Đầu đọc phục vụ tìm kiếm (có thể nhiều người tìm song song cùng lúc)
    writer: Mutex<IndexWriter>, // Đầu ghi (phải bọc Mutex vì Tantivy chỉ cho phép 1 luồng ghi tại 1 thời điểm)
    id_field: Field,            // Tay cầm (handle) trỏ tới cột "id"
    title_field: Field,         // Tay cầm trỏ tới cột "title"
    body_field: Field,          // Tay cầm trỏ tới cột "body"
}

// Khuôn JSON người dùng gửi lên ở POST /docs
#[derive(Deserialize)]
struct DocInput {
    id: String,
    title: String,
    body: String,
}

// Khuôn tham số trên URL ở GET /search?q=Rust&limit=5
#[derive(Deserialize)]
struct SearchParams {
    q: String,            // Từ khóa bắt buộc phải có
    limit: Option<usize>, // Số kết quả tối đa (không truyền thì mặc định là 10)
}

// Khuôn JSON cho từng kết quả tìm được
#[derive(Serialize)]
struct SearchHit {
    id: String,
    title: String,
    body: String,
    score: f32, // Điểm liên quan theo thuật toán BM25 (càng khớp điểm càng cao)
}

// Khuôn JSON tổng trả về cho GET /search
#[derive(Serialize)]
struct SearchResponse {
    query: String,        // Từ khóa người dùng đã gõ
    took_ms: f64,         // Thời gian tìm kiếm tính bằng mili-giây
    total_hits: usize,    // Tổng số kết quả trả về
    hits: Vec<SearchHit>, // Danh sách các tài liệu khớp
}

// --- 3. HANDLER NẠP TÀI LIỆU (POST /docs) ---
async fn add_docs(
    State(state): State<Arc<SearchState>>, // Lấy State dùng chung
    Json(docs): Json<Vec<DocInput>>,       // Parse mảng JSON gửi lên thành Vec<DocInput>
) -> Result<String, (StatusCode, String)> {
    let count = docs.len();                // Đếm xem có bao nhiêu tài liệu sắp nạp

    // Tạo khối ngoặc nhọn { ... } riêng để khóa Mutex tự động nhả ra ngay sau khi commit xong
    {
        // Khóa Mutex để lấy quyền ghi độc quyền vào IndexWriter
        let mut writer = state
            .writer
            .lock()
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

        // Duyệt từng tài liệu và đẩy vào bộ đệm của Writer
        for d in docs {
            writer
                .add_document(doc!(
                    state.id_field => d.id,
                    state.title_field => d.title,
                    state.body_field => d.body,
                ))
                .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        }

        // Chốt dữ liệu (commit) xuống ổ đĩa ./index_data
        writer
            .commit()
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    } // <-- Ra khỏi ngoặc này, biến `writer` bị hủy -> Mutex tự động mở khóa

    // Báo cho IndexReader nạp lại dữ liệu mới nhất vừa commit để tìm được ngay lập tức
    state
        .reader
        .reload()
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    println!("[Search] Da danh chi muc (index) thanh cong {count} tai lieu.");
    Ok(format!("OK: Da nap va danh chi muc {count} tai lieu.\n"))
}

// --- 4. HANDLER TÌM KIẾM (GET /search?q=...) ---
async fn search_docs(
    State(state): State<Arc<SearchState>>, // Lấy State dùng chung
    Query(params): Query<SearchParams>,    // Lấy tham số ?q=...&limit=... từ URL
) -> Result<Json<SearchResponse>, (StatusCode, String)> {
    let start = Instant::now();            // Bắt đầu bấm giờ
    let limit = params.limit.unwrap_or(10); // Nếu không truyền limit thì lấy mặc định 10

    // Lấy một phiên bản ảnh chụp (snapshot) của dữ liệu hiện tại để tìm kiếm
    let searcher = state.reader.searcher();

    // Tạo bộ phân tích câu truy vấn, chỉ định tìm trên cả 2 cột: title và body
    let query_parser = QueryParser::for_index(
        &state.index,
        vec![state.title_field, state.body_field],
    );

    // Chuyển chuỗi người dùng gõ (vd: "Rust") thành đối tượng Query của Tantivy
    let query = query_parser
        .parse_query(&params.q)
        .map_err(|e| (StatusCode::BAD_REQUEST, format!("Cu phap query loi: {e}")))?;

    // Thực thi tìm kiếm và lấy ra top `limit` tài liệu có điểm BM25 cao nhất
    // Kết quả trả về là danh sách các cặp: (điểm_số, địa_chỉ_tài_liệu_trong_ổ_đĩa)
    let top_docs = searcher
        .search(&query, &TopDocs::with_limit(limit))
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let mut hits = Vec::with_capacity(top_docs.len()); // Cấp phát sẵn mảng kết quả

    // Duyệt qua từng địa chỉ tìm được để đọc nội dung thật từ ổ đĩa
    for (score, doc_address) in top_docs {
        let retrieved: TantivyDocument = searcher
            .doc(doc_address)
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

        // Hàm nhỏ (closure) giúp trích xuất chuỗi String từ 1 cột bất kỳ của tài liệu
        let get_str = |field: Field| -> String {
            retrieved
                .get_first(field)          // Lấy giá trị đầu tiên của cột
                .and_then(|v| v.as_str())  // Ép kiểu sang &str
                .unwrap_or("")             // Nếu rỗng thì trả chuỗi ""
                .to_string()
        };

        // Đẩy kết quả đã ghép đủ thông tin vào mảng hits
        hits.push(SearchHit {
            id: get_str(state.id_field),
            title: get_str(state.title_field),
            body: get_str(state.body_field),
            score,
        });
    }

    // Tính tổng thời gian tìm kiếm (đổi từ giây sang mili-giây)
    let took_ms = start.elapsed().as_secs_f64() * 1000.0;
    println!(
        "[Search] q='{}' -> {} ket qua trong {:.3} ms",
        params.q,
        hits.len(),
        took_ms
    );

    // Trả về JSON cho client
    Ok(Json(SearchResponse {
        query: params.q,
        took_ms,
        total_hits: hits.len(),
        hits,
    }))
}

// --- 5. HÀM MAIN KHỞI TẠO TANTIVY & CHẠY SERVER ---
#[tokio::main]
async fn main() {
    // 1. Định nghĩa cấu trúc bảng (Schema) cho Search Engine
    let mut schema_builder = Schema::builder();
    let id_field = schema_builder.add_text_field("id", STRING | STORED);    // STRING: không tách từ; STORED: lưu lại để trả về
    let title_field = schema_builder.add_text_field("title", TEXT | STORED); // TEXT: tách từng từ để tìm toàn văn + lưu lại
    let body_field = schema_builder.add_text_field("body", TEXT | STORED);   // TEXT: tách từng từ để tìm toàn văn + lưu lại
    let schema = schema_builder.build();

    // 2. Tạo thư mục ./index_data trên ổ đĩa để lưu chỉ mục (tắt server bật lại không bị mất dữ liệu)
    let index_path = "./index_data";
    std::fs::create_dir_all(index_path).unwrap();
    let dir = MmapDirectory::open(index_path).unwrap();
    let index = Index::open_or_create(dir, schema).unwrap(); // Nếu có sẵn thì mở, chưa có thì tạo mới

    // 3. Khởi tạo Writer (cấp 50MB RAM làm bộ đệm khi đánh chỉ mục)
    let writer = index.writer(50_000_000).unwrap();

    // Khởi tạo Reader với chế độ ReloadPolicy::Manual (chủ động gọi .reload() sau khi add_docs)
    let reader = index
        .reader_builder()
        .reload_policy(ReloadPolicy::Manual)
        .try_into()
        .unwrap();

    // 4. Đóng gói tất cả vào Arc<SearchState> để chia sẻ cho các route Axum
    let state = Arc::new(SearchState {
        index,
        reader,
        writer: Mutex::new(writer),
        id_field,
        title_field,
        body_field,
    });

    // 5. Gắn route và khởi chạy HTTP server ở cổng 18082
    let app = Router::new()
        .route("/docs", post(add_docs))
        .route("/search", get(search_docs))
        .with_state(state);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:18082")
        .await
        .unwrap();
    println!("[mini-meilisearch] Dang chay tai http://127.0.0.1:18082");
    axum::serve(listener, app).await.unwrap();
}

// 4. Chạy và kiểm tra
// Cửa sổ 1:

// PowerShell


// cargo run
// Cửa sổ 2 — Nạp 4 tài liệu mẫu vào Search Engine:

// PowerShell


// $body = '[
//   {"id":"1","title":"Rust Async voi Tokio","body":"Huong dan lap trinh bat dong bo toc do cao bang Rust va Tokio runtime."},
//   {"id":"2","title":"Xay dung Reverse Proxy WAF","body":"Dung Axum va Reqwest de chan tan cong SQL Injection va XSS."},
//   {"id":"3","title":"WebRTC SFU Server bang Rust","body":"Truyen tai video do tre thap tu trinh duyet sang nhieu nguoi xem."},
//   {"id":"4","title":"Tantivy Full-Text Search","body":"Cong cu tim kiem toan van sieu nhanh tuong duong Elasticsearch viet bang Rust."}
// ]'
// Invoke-RestMethod -Method Post -Uri "http://127.0.0.1:18082/docs" -ContentType "application/json" -Body $body
// Test tìm kiếm và xem took_ms:

// PowerShell


// curl.exe "http://127.0.0.1:18082/search?q=Rust"
// curl.exe "http://127.0.0.1:18082/search?q=video"
// Bạn sẽ thấy kết quả trả về kèm điểm score (BM25) và took_ms chỉ khoảng 0.1 – 1.5 ms.
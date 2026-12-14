// Sang Bước 2: Tìm kiếm mờ (Fuzzy Search — gõ sai chính tả vẫn ra) + Highlight đoạn văn khớp từ khóa.

// Ta nâng cấp search_docs trong src/main.rs thêm 3 thứ ăn tiền của Meilisearch:

// Fuzzy Search (set_field_fuzzy): Tự động chấp nhận sai chính tả tối đa 2 ký tự (ví dụ gõ tntivy, rsut, wbrtc vẫn tìm ra đúng tài liệu) và hỗ trợ gõ dở đầu từ (prefix: true).

// Title Boost (set_field_boost): Ưu tiên điểm cao gấp đôi (2.0) nếu từ khóa xuất hiện trong title thay vì chỉ nằm trong body.

// Snippet Highlight (SnippetGenerator): Tự động cắt đoạn văn khớp từ khóa và bọc thẻ <b>...</b> quanh từ tìm thấy.

use axum::{
    extract::{Query, State},
    http::StatusCode,
    routing::{get, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex};
use std::time::Instant;
use tantivy::{
    collector::TopDocs,
    directory::MmapDirectory,
    doc,
    query::QueryParser,
    schema::{Field, Schema, Value, STORED, STRING, TEXT},
    snippet::SnippetGenerator, // [M] Công cụ tự cắt đoạn văn & bôi đậm <b>từ khóa</b>
    Index, IndexReader, IndexWriter, ReloadPolicy, TantivyDocument,
};

struct SearchState {
    index: Index,
    reader: IndexReader,
    writer: Mutex<IndexWriter>,
    id_field: Field,
    title_field: Field,
    body_field: Field,
}

#[derive(Deserialize)]
struct DocInput {
    id: String,
    title: String,
    body: String,
}

#[derive(Deserialize)]
struct SearchParams {
    q: String,
    limit: Option<usize>,
    fuzzy: Option<bool>, // [M] Cho phép bật/tắt Fuzzy Search qua ?fuzzy=true (mặc định là true)
}

#[derive(Serialize)]
struct SearchHit {
    id: String,
    title: String,
    body: String,
    highlight: String, // [M] Đoạn văn bản đã bôi đậm từ khóa bằng thẻ <b>...</b>
    score: f32,
}

#[derive(Serialize)]
struct SearchResponse {
    query: String,
    fuzzy: bool, // [M] Hiển thị trạng thái Fuzzy đang bật hay tắt
    took_ms: f64,
    total_hits: usize,
    hits: Vec<SearchHit>,
}

async fn add_docs(
    State(state): State<Arc<SearchState>>,
    Json(docs): Json<Vec<DocInput>>,
) -> Result<String, (StatusCode, String)> {
    let count = docs.len();
    {
        let mut writer = state
            .writer
            .lock()
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

        for d in docs {
            writer
                .add_document(doc!(
                    state.id_field => d.id,
                    state.title_field => d.title,
                    state.body_field => d.body,
                ))
                .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        }
        writer
            .commit()
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    }

    state
        .reader
        .reload()
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    println!("[Search] Da danh chi muc (index) thanh cong {count} tai lieu.");
    Ok(format!("OK: Da nap va danh chi muc {count} tai lieu.\n"))
}

async fn search_docs(
    State(state): State<Arc<SearchState>>,
    Query(params): Query<SearchParams>,
) -> Result<Json<SearchResponse>, (StatusCode, String)> {
    let start = Instant::now();
    let limit = params.limit.unwrap_or(10);
    let use_fuzzy = params.fuzzy.unwrap_or(true); // [M] Mặc định bật tìm kiếm mờ

    let searcher = state.reader.searcher();

    // [M] Thêm `mut` để cấu hình boost và fuzzy cho QueryParser
    let mut query_parser = QueryParser::for_index(
        &state.index,
        vec![state.title_field, state.body_field],
    );

    // [M] Ưu tiên kết quả khớp ở tiêu đề (title) gấp 2 lần nội dung (body)
    query_parser.set_field_boost(state.title_field, 2.0);

    // [M] Bật Fuzzy Search:
    // - prefix = true: gõ dở đầu từ (vd: "toki") vẫn khớp "tokio"
    // - distance = 2: cho phép sai tối đa 2 ký tự (vd: "tntivy" -> "tantivy")
    // - transposition_cost_one = true: gõ đảo 2 chữ liền nhau (vd: "rsut" -> "rust") chỉ tính là 1 lỗi
    if use_fuzzy {
        query_parser.set_field_fuzzy(state.title_field, true, 2, true);
        query_parser.set_field_fuzzy(state.body_field, true, 2, true);
    }

    let query = query_parser
        .parse_query(&params.q)
        .map_err(|e| (StatusCode::BAD_REQUEST, format!("Cu phap query loi: {e}")))?;

    let top_docs = searcher
        .search(&query, &TopDocs::with_limit(limit))
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    // [M] Tạo bộ cắt & bôi đậm đoạn văn bản trên cột `body`
    let snippet_gen = SnippetGenerator::create(&searcher, &*query, state.body_field)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let mut hits = Vec::with_capacity(top_docs.len());
    for (score, doc_address) in top_docs {
        let retrieved: TantivyDocument = searcher
            .doc(doc_address)
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

        let get_str = |field: Field| -> String {
            retrieved
                .get_first(field)
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string()
        };

        // [M] Sinh đoạn HTML highlight (nếu chỉ khớp ở title mà body không có -> lấy body gốc)
        let body = get_str(state.body_field);
        let snippet_html = snippet_gen.snippet_from_doc(&retrieved).to_html();
        let highlight = if snippet_html.is_empty() {
            body.clone()
        } else {
            snippet_html
        };

        hits.push(SearchHit {
            id: get_str(state.id_field),
            title: get_str(state.title_field),
            body,
            highlight,
            score,
        });
    }

    let took_ms = start.elapsed().as_secs_f64() * 1000.0;
    println!(
        "[Search] q='{}' (fuzzy={}) -> {} ket qua trong {:.3} ms",
        params.q,
        use_fuzzy,
        hits.len(),
        took_ms
    );

    Ok(Json(SearchResponse {
        query: params.q,
        fuzzy: use_fuzzy,
        took_ms,
        total_hits: hits.len(),
        hits,
    }))
}

#[tokio::main]
async fn main() {
    let mut schema_builder = Schema::builder();
    let id_field = schema_builder.add_text_field("id", STRING | STORED);
    let title_field = schema_builder.add_text_field("title", TEXT | STORED);
    let body_field = schema_builder.add_text_field("body", TEXT | STORED);
    let schema = schema_builder.build();

    let index_path = "./index_data";
    std::fs::create_dir_all(index_path).unwrap();
    let dir = MmapDirectory::open(index_path).unwrap();
    let index = Index::open_or_create(dir, schema).unwrap();

    let writer = index.writer(50_000_000).unwrap();
    let reader = index
        .reader_builder()
        .reload_policy(ReloadPolicy::Manual)
        .try_into()
        .unwrap();

    let state = Arc::new(SearchState {
        index,
        reader,
        writer: Mutex::new(writer),
        id_field,
        title_field,
        body_field,
    });

    let app = Router::new()
        .route("/docs", post(add_docs))
        .route("/search", get(search_docs))
        .with_state(state);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:18082")
        .await
        .unwrap();
    println!("[mini-meilisearch] Buoc 2 (Fuzzy + Highlight) dang chay tai http://127.0.0.1:18082");
    axum::serve(listener, app).await.unwrap();
}

// 2. Chạy và kiểm tra Fuzzy Search + Highlight
// Tắt server cũ (Ctrl + C) rồi chạy lại cargo run (dữ liệu 4 tài liệu đã lưu sẵn trong ./index_data nên không cần nạp lại).

// Ở cửa sổ PowerShell 2, thử gõ sai chính tả:

// Gõ đảo chữ rsut (thay vì rust):

// PowerShell


// curl.exe "http://127.0.0.1:18082/search?q=rsut"
// Gõ thiếu chữ tntivy (thay vì tantivy) và xem highlight có thẻ <b>:

// PowerShell


// curl.exe "http://127.0.0.1:18082/search?q=tntivy"
// Thử tắt fuzzy (fuzzy=false) để so sánh sự khác biệt (sẽ ra 0 kết quả):

// PowerShell


// curl.exe "http://127.0.0.1:18082/search?q=tntivy&fuzzy=false"

// Sang Bước 3 (bước cuối của mini-meilisearch): Giao diện Web Autocomplete (< 5ms) + Form nạp tài liệu trực tiếp trên trình duyệt.

// Ta bổ sung 2 điểm vào src/main.rs:

// Xử lý trường hợp ô tìm kiếm rỗng (q.trim().is_empty()) trả về mảng rỗng ngay thay vì báo lỗi cú pháp Tantivy.

// Thêm route GET / trả về trang Web giao diện giống Meilisearch: gõ tới đâu gọi /search tức thì tới đó, hiện tốc độ ms, bôi vàng từ khóa <b>...</b>, bật/tắt Fuzzy Search, kèm form thêm tài liệu mới ngay trên web.

use axum::{
    extract::{Query, State},
    http::StatusCode,
    response::Html, // [M] Trả về trang giao diện Web Autocomplete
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
    snippet::SnippetGenerator,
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
    fuzzy: Option<bool>,
}

#[derive(Serialize)]
struct SearchHit {
    id: String,
    title: String,
    body: String,
    highlight: String,
    score: f32,
}

#[derive(Serialize)]
struct SearchResponse {
    query: String,
    fuzzy: bool,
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
    let use_fuzzy = params.fuzzy.unwrap_or(true);

    // [M] Nếu người dùng xóa trắng ô tìm kiếm -> trả về rỗng ngay (không gọi Tantivy)
    if params.q.trim().is_empty() {
        return Ok(Json(SearchResponse {
            query: params.q,
            fuzzy: use_fuzzy,
            took_ms: 0.0,
            total_hits: 0,
            hits: vec![],
        }));
    }

    let searcher = state.reader.searcher();
    let mut query_parser = QueryParser::for_index(
        &state.index,
        vec![state.title_field, state.body_field],
    );

    query_parser.set_field_boost(state.title_field, 2.0);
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

// [M] Trang giao diện Web Autocomplete + Thêm tài liệu trực tiếp
async fn index_page() -> Html<&'static str> {
    Html(r##"<!DOCTYPE html>
<html lang="vi">
<head>
  <meta charset="UTF-8">
  <title>mini-meilisearch | Tantivy + Axum</title>
  <style>
    body { font-family: system-ui, sans-serif; max-width: 780px; margin: 28px auto; padding: 0 16px; background: #f8fafc; color: #0f172a; }
    .search-box { width: 100%; padding: 12px 14px; font-size: 16px; border: 2px solid #cbd5e1; border-radius: 8px; box-sizing: border-box; }
    .search-box:focus { outline: none; border-color: #2563eb; }
    .meta { display: flex; justify-content: space-between; align-items: center; margin: 10px 0 16px; font-size: 14px; color: #475569; }
    .card { background: #fff; border: 1px solid #e2e8f0; border-radius: 8px; padding: 12px 16px; margin-bottom: 10px; }
    .card h3 { margin: 0 0 6px; font-size: 16px; color: #1e293b; }
    .card p { margin: 0; font-size: 14px; color: #334155; line-height: 1.5; }
    .card b { background: #fef08a; padding: 1px 3px; border-radius: 3px; }
    .score { float: right; font-size: 12px; color: #64748b; }
    .add-box { margin-top: 28px; background: #fff; border: 1px solid #e2e8f0; border-radius: 8px; padding: 16px; }
    .add-box input, .add-box textarea { width: 100%; padding: 8px; margin: 6px 0 10px; border: 1px solid #cbd5e1; border-radius: 6px; box-sizing: border-box; }
    button { background: #2563eb; color: #fff; border: none; padding: 8px 16px; border-radius: 6px; cursor: pointer; font-weight: 600; }
    button:hover { background: #1d4ed8; }
  </style>
</head>
<body>
  <h2>mini-meilisearch — Full-Text Search &amp; Autocomplete</h2>

  <input id="q" class="search-box" type="text" placeholder="Go tu khoa (thu go sai chinh ta nhu: rsut, tntivy, wbrtc...)" autofocus />

  <div class="meta">
    <span id="stats">San sang tim kiem...</span>
    <label><input type="checkbox" id="fuzzy" checked /> Bat Fuzzy Search (sai chinh ta)</label>
  </div>

  <div id="results"></div>

  <div class="add-box">
    <h3 style="margin-top:0">Them tai lieu moi vao Index</h3>
    <input id="docTitle" placeholder="Tieu de (vd: Lap trinh Embedded Linux)" />
    <textarea id="docBody" rows="3" placeholder="Noi dung tai lieu..."></textarea>
    <button onclick="addDoc()">Danh chi muc ngay</button>
    <span id="addMsg" style="margin-left:10px;font-size:13px;color:#16a34a"></span>
  </div>

  <script>
    const qEl = document.getElementById("q");
    const fuzzyEl = document.getElementById("fuzzy");
    const statsEl = document.getElementById("stats");
    const resultsEl = document.getElementById("results");

    async function doSearch() {
      const q = qEl.value.trim();
      if (!q) {
        statsEl.textContent = "San sang tim kiem...";
        resultsEl.innerHTML = "";
        return;
      }

      const url = `/search?q=${encodeURIComponent(q)}&fuzzy=${fuzzyEl.checked}`;
      const res = await fetch(url);
      if (!res.ok) return;
      const data = await res.json();

      statsEl.innerHTML = `Tim thay <b>${data.total_hits}</b> ket qua trong <b>${data.took_ms.toFixed(2)} ms</b>`;
      resultsEl.innerHTML = data.hits.map(h => `
        <div class="card">
          <span class="score">BM25: ${h.score.toFixed(2)}</span>
          <h3>#${h.id} — ${h.title}</h3>
          <p>${h.highlight}</p>
        </div>
      `).join("");
    }

    // Gõ phím tới đâu tìm ngay tới đó (Instant Autocomplete)
    qEl.addEventListener("input", doSearch);
    fuzzyEl.addEventListener("change", doSearch);

    async function addDoc() {
      const title = document.getElementById("docTitle").value.trim();
      const body = document.getElementById("docBody").value.trim();
      if (!title || !body) return;

      const id = String(Date.now()).slice(-4);
      const res = await fetch("/docs", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify([{ id, title, body }])
      });

      document.getElementById("addMsg").textContent = await res.text();
      document.getElementById("docTitle").value = "";
      document.getElementById("docBody").value = "";
      doSearch();
    }
  </script>
</body>
</html>"##)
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
        .route("/", get(index_page)) // [M] Gắn giao diện Web Autocomplete
        .route("/docs", post(add_docs))
        .route("/search", get(search_docs))
        .with_state(state);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:18082")
        .await
        .unwrap();
    println!("[mini-meilisearch] Dang chay tai http://127.0.0.1:18082");
    axum::serve(listener, app).await.unwrap();
}

// 2. Chạy và trải nghiệm trên trình duyệt
// Tắt server cũ (Ctrl + C) rồi chạy lại:

// PowerShell


// cargo run
// Mở [http://127.0.0.1:18082](http://127.0.0.1:18082) trên trình duyệt:

// Gõ từng chữ r → rs → rsut hoặc tntivy để xem kết quả bật ra ngay lập tức dưới 1–2 ms kèm phần bôi vàng từ khóa.

// Thử bỏ tick Bat Fuzzy Search để thấy sự khác biệt ngay.

// Nhập thử 1 tài liệu mới ở form bên dưới, bấm Danh chi muc ngay rồi gõ tìm lại — sẽ thấy kết quả xuất hiện tức thì.
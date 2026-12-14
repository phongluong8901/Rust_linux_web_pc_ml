Bắt đầu Nhóm 8 (Search Engine, Background Queue & Edge) với Project 18: mini-meilisearch (tantivy + axum).

tantivy là thư viện lõi tìm kiếm toàn văn (Full-Text Search) viết bằng Rust — tương đương Apache Lucene nhưng tốc độ cực nhanh và tốn rất ít RAM.

Lộ trình 3 bước cho mini-meilisearch:

Bước 1: Dựng lõi Tantivy + Axum API (POST /docs nạp tài liệu & đánh chỉ mục ra ổ đĩa, GET /search?q=... tìm kiếm toàn văn chấm điểm BM25 và đo thời gian truy vấn tính bằng ms).

Bước 2: Nâng cấp Tìm kiếm mờ (Fuzzy Search — gõ sai chính tả vẫn ra) + Highlight đoạn văn khớp từ khóa.

Bước 3: Thêm Autocomplete (gợi ý gõ tới đâu ra tới đó < 5ms) kèm giao diện Web trực quan giống Meilisearch.
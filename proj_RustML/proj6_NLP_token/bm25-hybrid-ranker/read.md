Sang Project 3 (project cuối cùng của Nhóm 6 — NLP & Tokenizers): bm25-hybrid-ranker (rayon) — xây dựng bộ chỉ mục đảo (Inverted Index) và chấm điểm Okapi BM25 thuần Rust song song đa luồng, rồi ở Bước 2 kết hợp với Vector Search bằng thuật toán Reciprocal Rank Fusion (RRF) thành một hệ thống Hybrid Search thực thụ (kiến trúc chuẩn của các hệ thống RAG hiện đại như Qdrant, Weaviate, Elasticsearch).

Trước khi đọc code, bạn chỉ cần nắm 3 ý cốt lõi của BM25 & Inverted Index:

Inverted Index (Chỉ mục đảo):
Thay vì quét từng văn bản để tìm từ khóa (chậm $O(N)$), ta lập bảng ánh xạ ngược: từ khóa -> [(doc_id, tần suất xuất hiện tf), ...]. Khi người dùng tìm từ "rust", ta tra bảng $O(1)$ và chỉ chấm điểm đúng những tài liệu thực sự chứa từ đó.
Công thức chấm điểm Okapi BM25:
$$\text{BM25}(D, Q) = \sum_{q \in Q} \text{IDF}(q) \cdot \frac{tf(q, D) \cdot (k_1 + 1)}{tf(q, D) + k_1 \cdot \left(1 - b + b \cdot \frac{\vert{}D\vert{}}{\text{avgdl}}\right)}$$
IDF (Inverse Document Frequency): Từ càng hiếm trong toàn bộ kho tài liệu thì điểm càng cao (từ phổ biến như "the", "is" điểm rất thấp).
$k_1$ (mặc định 1.5): Bão hòa tần suất từ (term frequency saturation) — lặp lại 1 từ 100 lần không giúp tăng điểm gấp 100 lần.
$b$ (mặc định 0.75): Chuẩn hóa độ dài tài liệu — phạt nhẹ các tài liệu quá dài chứa nhiều từ khóa một cách ngẫu nhiên.
Song song hóa với rayon:
Với hàng chục nghìn tài liệu hoặc truy vấn, rayon cho phép chia nhỏ danh sách và chấm điểm trên toàn bộ các nhân CPU chỉ bằng cách đổi .iter() thành .par_iter().

Lộ trình 2 bước cho bm25-hybrid-ranker:

Bước 1: Tự cài đặt Inverted Index + Okapi BM25 thuần Rust, tăng tốc bằng rayon, benchmark tốc độ tìm kiếm trên 20.000 tài liệu.
Bước 2: Kết hợp BM25 (tìm theo từ khóa chính xác) với Dense Vector Search (Cosine Similarity theo ngữ nghĩa) bằng thuật toán Reciprocal Rank Fusion (RRF) để tạo thành Hybrid Search Ranker hoàn chỉnh.
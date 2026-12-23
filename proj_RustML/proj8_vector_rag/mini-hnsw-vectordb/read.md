Bắt đầu Nhóm 8 (Vector Database, RAG & AI Agents) với Project 1: mini-hnsw-vectordb (rayon + serde) — tự cài đặt thuật toán chỉ mục đồ thị HNSW (Hierarchical Navigable Small World) từ đầu để tìm kiếm láng giềng gần nhất (ANN) tốc độ mili-giây.

Trước khi đọc code, bạn chỉ cần nắm 3 ý cốt lõi của HNSW:

Cấu trúc Skip-List đa tầng trên đồ thị:
Thay vì duyệt tuyến tính toàn bộ $N$ vector ($O(N)$), HNSW xếp các vector thành nhiều tầng. Tầng cao nhất rất thưa (dùng để "nhảy bước dài" xuyên qua không gian), tầng 0 chứa 100% vector (dùng để tìm chi tiết).
Mỗi vector mới được gán ngẫu nhiên tầng tối đa theo phân phối hàm mũ: $l = \lfloor -\ln(u) \cdot m_L \rfloor$ với $m_L = 1 / \ln(M)$.
Tìm kiếm 2 pha (Greedy ở tầng trên $\rightarrow$ Beam Search ở tầng 0):
Từ đỉnh đầu vào (entry_point) ở tầng cao nhất, ta nhảy tham lam (ef = 1) sang láng giềng gần hơn cho đến khi chạm cực tiểu cục bộ, rồi tụt xuống tầng dưới.
Tại tầng 0, ta chạy search_layer với 2 hàng đợi ưu tiên (candidates min-heap và results max-heap kích thước ef_search) để mở rộng tìm kiếm và lấy ra Top-K chính xác nhất.
Kết nối hai chiều & Cắt tỉa (M và M_max0 = 2*M):
Khi chèn vector mới vào tầng $l$, ta nối 2 chiều với M láng giềng gần nhất. Nếu một láng giềng cũ có số cạnh vượt quá giới hạn, ta cắt tỉa giữ lại đúng M kết nối gần nhất để đồ thị luôn gọn nhẹ và điều hướng nhanh.

Lộ trình 2 bước cho mini-hnsw-vectordb:

Bước 1: Tự cài đặt trọn bộ lõi HNSW thuần Rust (insert, search_layer, search), chạy benchmark so sánh trực tiếp HNSW vs Brute-Force (rayon) trên 20.000 vector 64 chiều — đo đồng thời tốc độ (ms) và độ chính xác (Recall@10).
Bước 2: Thêm Serialize/Deserialize chỉ mục ra đĩa (serde), Batch Search song song (rayon), và Metadata Filtering (lọc theo thuộc tính ngay trong lúc duyệt đồ thị).
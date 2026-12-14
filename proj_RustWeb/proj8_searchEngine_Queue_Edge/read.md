- Nhóm 8: Search Engine, Background Queue & Edge (WASI)
Các thành phần backend chuyên sâu thường phải thuê dịch vụ ngoài (như Algolia, Celery, Cloudflare).

Gợi ý 14 — mini-meilisearch (tantivy + axum): Tự làm công cụ tìm kiếm toàn văn (Full-text Search Engine) cho web. Dùng lõi tantivy để đánh chỉ mục, hỗ trợ tìm kiếm mờ (sai chính tả vẫn ra) và autocomplete dưới 5ms.

Gợi ý 15 — job-queue-web (axum + Redis Streams / SQLite): Hệ thống hàng đợi tác vụ nền (giống Celery/Sidekiq) có giao diện web theo dõi tiến độ: nhận job qua HTTP, phân phối cho nhiều worker chạy ngầm, tự retry khi lỗi (exponential backoff) và lưu Dead Letter Queue.

Gợi ý 16 — edge-worker (worker-rs — Cloudflare Workers): Viết API rút gọn link hoặc proxy xử lý ảnh chạy thẳng trên Edge (WebAssembly phía server), không cần thuê VPS, độ trễ toàn cầu dưới 10ms.

# ---
cargo new job-queue-web
cd job-queue-web

- 

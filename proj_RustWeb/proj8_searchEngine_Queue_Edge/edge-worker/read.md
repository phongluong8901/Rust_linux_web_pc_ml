Sang Project 20 (project cuối của Nhóm 8): edge-worker (WebAssembly phía Server — Cloudflare Workers bằng worker-rs).

Khác với axum chạy trên tiến trình OS (VPS), edge-worker biên dịch code Rust sang WebAssembly (.wasm) rồi chạy bên trong V8 Isolate tại các node Edge. Ta sẽ dùng wrangler dev để giả lập hoàn chỉnh môi trường Cloudflare Edge (kèm cả KV Database) ngay trên máy Windows của bạn mà không cần tạo tài khoản hay thẻ thanh toán.

Lộ trình 3 bước:

Bước 1: Cài toolchain WebAssembly (wasm32-unknown-unknown + worker-build), dựng khung edge-worker và chạy thử Edge server cục bộ bằng wrangler.

Bước 2: Xây dựng API Rút gọn Link (URL Shortener) lưu dữ liệu bằng Edge KV Store (POST /shorten tạo link ngắn, GET /:code tự động chuyển hướng 302).

Bước 3: Thêm Thống kê lượt click + Thông tin Edge (GET /stats/:code) và Giao diện Web (GET /) chạy thẳng từ file .wasm.

Bước 1: Dựng khung edge-worker (Rust → WebAssembly) & Chạy cục bộ
1. Cài công cụ biên dịch WebAssembly (chỉ cần chạy 1 lần)
Yêu cầu máy đã có Node.js (npx). Chạy 2 lệnh sau trong PowerShell:

PowerShell


rustup target add wasm32-unknown-unknown
cargo install worker-build

# ---

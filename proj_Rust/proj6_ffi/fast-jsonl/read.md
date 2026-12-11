Sang Project 3/3 (Chốt Nhóm 1 — Tầng 5): fast-jsonl (Đọc, parse & thống kê file JSONL/Log hàng chục–trăm MB song song bằng Rust cho Python).

Điểm ăn tiền của project này so với fast-vec:

Không truyền dữ liệu qua FFI: Python chỉ truyền đúng đường dẫn file (path), Rust tự đọc thẳng file vào RAM, nhả GIL và chia dòng chạy song song bằng rayon.

Zero-copy Deserialization (serde): Dùng LogEntry<'a> mượn thẳng lát cắt &'a str từ buffer byte thay vì cấp phát String mới cho từng dòng.

Fold/Reduce không khóa (lock-free): Mỗi luồng CPU tự cộng dồn bảng thống kê riêng rồi mới gộp lại ở cuối — không cần Mutex.

# ---

Kết quả rất đẹp: lọc 500,000 dòng log xuống còn 20,329 dòng chỉ mất 53.58 ms (nhanh hơn Python 21.2x).

fast-jsonl là một thư viện tăng tốc xử lý file dữ liệu dạng JSONL (JSON Lines) viết bằng Rust để Python gọi trực tiếp.

File .jsonl là gì? Là định dạng file mà mỗi dòng là một object JSON độc lập. Đây là định dạng tiêu chuẩn phổ biến nhất hiện nay cho log hệ thống và dữ liệu huấn luyện AI/LLM.

2 chức năng bạn vừa viết:

analyze_jsonl: Đọc toàn bộ file, đếm số lượng theo mức độ (INFO/WARN/ERROR) và tính độ trễ trung bình theo từng service.

filter_jsonl: Lọc ra các dòng thỏa điều kiện (ví dụ chỉ lấy ERROR có latency >= 200ms) và xuất thẳng ra file .jsonl mới.

Tác dụng thực tế
Tiền xử lý dữ liệu AI / Fine-tuning (SFT, DPO, RAG): Các bộ dataset huấn luyện LLM hoặc log hội thoại AI thường ở dạng .jsonl nặng vài GB. Dùng Python thuần (json.loads) để lọc rác, lọc mẫu lỗi hoặc thống kê mất hàng chục phút; thay lõi bằng fast-jsonl giúp rút xuống còn vài giây.

Phân tích Log Server / DevOps: Khi hệ thống backend (FastAPI, Nginx, microservice) gặp sự cố và sinh ra file log hàng trăm MB, bạn có thể lọc nhanh toàn bộ request lỗi hoặc request chậm mà không làm treo RAM hay chờ đợi lâu.

Bài học kiến trúc FFI quan trọng nhất: Thay vì đẩy hàng triệu dòng dữ liệu từ Python sang Rust (rất tốn phí copy), Python chỉ truyền đúng đường dẫn file. Rust tự đọc đĩa, mượn thẳng lát cắt byte (&'a str, zero-copy), chia đa nhân bằng rayon để lọc và ghi thẳng ra file đích, rồi chỉ trả về đúng 1 con số kết quả cho Python.
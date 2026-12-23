Bắt đầu Nhóm 6 (Xử lý Ngôn ngữ Tự nhiên & Tokenizer — NLP & Tokenizers) với Project 1: bpe-tokenizer-from-scratch (thuần Rust) — tự cài đặt thuật toán Byte-Level Byte-Pair Encoding (BPE) (chính là nền tảng của tiktoken trong GPT-4 và tokenizer của Qwen/LLaMA) hoàn toàn không dùng thư viện ngoài.

Trước khi đọc code, bạn chỉ cần nắm 3 ý cốt lõi của Byte-Level BPE:

Khởi đầu từ 256 byte UTF-8 (0..=255):
Thay vì tách theo từ (dễ gặp lỗi <UNK> khi gặp từ lạ, tiếng Việt có dấu, emoji hay code), Byte-Level BPE coi mọi văn bản chỉ là một chuỗi byte thô u8 (ép sang u32 từ 0 đến 255). Nhờ đó, không bao giờ có từ ngoài từ điển (0% <UNK>).
Vòng lặp Huấn luyện (Training = Nén tham lam):
Bước 1: Đếm tần suất xuất hiện của mọi cặp token đứng liền kề (a, b) trong chuỗi.
Bước 2: Chọn cặp (a, b) xuất hiện nhiều nhất, gán cho nó một ID mới (bắt đầu từ 256, rồi 257, 258...) và thay thế toàn bộ cặp (a, b) trong chuỗi bằng ID mới đó.
Lặp lại cho đến khi đạt kích thước từ điển mong muốn (vocab_size).
Bảng luật gộp (merges) là "linh hồn" của Tokenizer:
Mỗi lần gộp (a, b) -> new_id được ghi lại theo đúng thứ tự. Khi muốn mã hóa (encode) văn bản mới ở Bước 2, ta sẽ áp dụng lại đúng danh sách merges này.

Lộ trình 2 bước cho bpe-tokenizer-from-scratch:

Bước 1: Tự cài đặt lõi Huấn luyện BPE thuần Rust (get_stats, merge, xây dựng vocab + merges), chạy trên tập văn bản mẫu (gồm cả tiếng Anh lẫn tiếng Việt UTF-8) và xem các token mới được học ra.
Bước 2: Hoàn thiện encode(&str) -> Vec<u32> (áp dụng đúng thứ tự ưu tiên merges), decode(&[u32]) -> String, kiểm chứng khôi phục chính xác 100% chuỗi gốc (kể cả tiếng Việt có dấu) và đo tỷ lệ nén.
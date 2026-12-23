- Nhóm 6: Xử lý Ngôn ngữ Tự nhiên & Tokenizer (NLP & Tokenizers)
Tối ưu hóa bước tách từ và phân loại văn bản tốc độ cao.
bpe-tokenizer-from-scratch (thuần Rust): Tự cài đặt thuật toán Byte-Pair Encoding (BPE) huấn luyện bộ từ điển từ tập văn bản thô (nền tảng của GPT/LLaMA).
fast-ner-classifier (tokenizers + ort): Kết hợp crate tokenizers của Hugging Face với mô hình BERT/DeBERTa ONNX để trích xuất thực thể (NER) và phân loại cảm xúc hàng nghìn câu/giây.
bm25-hybrid-ranker (rayon): Xây dựng bộ chỉ mục đảo (Inverted Index) và chấm điểm BM25 thuần Rust để kết hợp với Vector Search thành hệ thống tìm kiếm lai.
# ---
cargo new bpe-tokenizer-from-scratch
cd bpe-tokenizer-from-scratch

# ---
cargo new fast-ner-classifier
cd fast-ner-classifier
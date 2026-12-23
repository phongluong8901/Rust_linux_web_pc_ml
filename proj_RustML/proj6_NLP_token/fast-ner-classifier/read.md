Sang Project 2 của Nhóm 6 (NLP & Tokenizers): fast-ner-classifier (tokenizers + ort) — kết hợp crate tokenizers của Hugging Face (nếu dùng file tokenizer.json thật) với ort (ONNX Runtime) để thực hiện Named Entity Recognition (NER — trích xuất thực thể) và Sentiment Classification (phân loại cảm xúc) tốc độ cao.

Trước khi đọc code, bạn chỉ cần nắm 3 ý cốt lõi của pipeline BERT/DeBERTa NER + Sentiment:

Ba đầu vào chuẩn của BERT / DeBERTa:
input_ids ([B, L]): Dãy ID token từ tokenizer (đã thêm [CLS] ở đầu và [SEP] ở cuối).
attention_mask ([B, L]): 1 cho token thật, 0 cho token đệm <pad>.
token_type_ids ([B, L]): Thường là toàn số 0 khi chỉ đưa vào 1 câu đơn.
Định dạng nhãn BIO cho NER (Begin – Inside – Outside):
Đầu ra của mô hình NER có shape [B, L, num_labels] (mỗi token nhận 1 nhãn).
Các nhãn phổ biến: O (không phải thực thể), B-PER / I-PER (tên người), B-ORG / I-ORG (tổ chức), B-LOC / I-LOC (địa điểm). Ta gộp các token liên tiếp B-X theo sau bởi I-X để thu được thực thể hoàn chỉnh (vd: ["Elon", "Musk"] $\rightarrow$ Elon Musk (PER)).
Phân loại cảm xúc (Sequence Classification):
Lấy vector của token [CLS] (hoặc đầu ra [B, 3] ứng với Negative, Neutral, Positive), chạy hàm Softmax để lấy xác suất và chốt nhãn cảm xúc.

Lộ trình 2 bước cho fast-ner-classifier:

Bước 1: Dựng Tokenizer Wrapper (hỗ trợ nạp tokenizer.json của Hugging Face qua crate tokenizers, hoặc dùng bộ tách từ tích hợp sẵn nếu chưa tải file), Batch Padding, và NER BIO Decoder (gom B-* / I-* thành thực thể hoàn chỉnh).
Bước 2: Tích hợp ONNX Runtime (ort) cho cả NER lẫn Sentiment Classification và benchmark throughput (đo số câu xử lý trên giây).
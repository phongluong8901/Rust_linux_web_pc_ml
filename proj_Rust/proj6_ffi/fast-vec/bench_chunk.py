# Nhập thư viện `time` để đo thời gian thực thi chính xác
import time
# Nhập trực tiếp thư viện native `.pyd` vừa được biên dịch từ Rust bằng `maturin`
import fast_vec

# Tạo 1 tài liệu mẫu gồm 500 từ nối với nhau bằng dấu cách ("token_0 token_1 ... token_499")
sample_doc = " ".join([f"token_{i}" for i in range(500)])
# Nhân bản lên thành danh sách 2,000 tài liệu (tổng cộng 1,000,000 từ)
docs = [sample_doc for _ in range(2000)]

# Cấu hình cắt mỗi chunk 100 từ
CHUNK_WORDS = 100
# Cấu hình gối đầu 20 từ giữa 2 chunk liên tiếp
OVERLAP = 20


# Viết lại đúng thuật toán cắt chunk tương tự bằng Python thuần để làm mốc so sánh
def chunk_py(docs, chunk_words, overlap):
    # Tính bước nhảy trượt cửa sổ, tối thiểu là 1
    step = max(1, chunk_words - overlap)
    # Danh sách chứa kết quả của tất cả tài liệu
    out = []
    # Duyệt tuần tự từng tài liệu (Python chỉ chạy trên 1 nhân CPU)
    for doc in docs:
        # Tách văn bản thành list các từ
        words = doc.split()
        # Danh sách chunk của tài liệu hiện tại
        chunks = []
        # Vị trí bắt đầu của cửa sổ
        start = 0
        # Lặp đến khi hết từ
        while start < len(words):
            # Vị trí kết thúc của cửa sổ
            end = min(start + chunk_words, len(words))
            # Ghép lát cắt từ thành chuỗi chunk và thêm vào list
            chunks.append(" ".join(words[start:end]))
            # Dừng nếu đã chạm cuối văn bản
            if end == len(words):
                break
            # Dịch cửa sổ sang phải
            start += step
        # Lưu danh sách chunk của tài liệu này vào kết quả tổng
        out.append(chunks)
    # Trả về kết quả
    return out


# Bấm giờ bắt đầu chạy bản Python thuần (dùng `perf_counter` có độ phân giải nano-giây)
t0 = time.perf_counter()
# Chạy hàm Python thuần
py_res = chunk_py(docs, CHUNK_WORDS, OVERLAP)
# Tính tổng thời gian chạy bằng mili-giây (ms)
t_py = (time.perf_counter() - t0) * 1000

# Bấm giờ bắt đầu chạy bản Rust Native Extension
t0 = time.perf_counter()
# Gọi thẳng hàm Rust từ Python (bên trong Rust sẽ nhả GIL và chạy đa nhân bằng Rayon)
rs_res = fast_vec.chunk_documents(docs, CHUNK_WORDS, OVERLAP)
# Tính tổng thời gian chạy (đã bao gồm cả chi phí truyền dữ liệu qua lại FFI) bằng ms
t_rs = (time.perf_counter() - t0) * 1000

# In kiểm chứng số lượng chunk của tài liệu đầu tiên xem Python và Rust có khớp nhau không
print(f"Docs: {len(docs)} | Chunks/doc: Python={len(py_res[0])} vs Rust={len(rs_res[0])}")
# In thời gian chạy của Python thuần
print(f"  - Python : {t_py:.2f} ms")
# In thời gian chạy của Rust
print(f"  - Rust   : {t_rs:.2f} ms")
# In hệ số tăng tốc (Python chia cho Rust)
print(f"  - Speedup: {t_py / t_rs:.1f}x")
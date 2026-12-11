Sang Project 2/3 (Nhóm 1 — Tầng 5): fast-vec (Text Chunker & Top-K Cosine Similarity Search cho AI/RAG).

Vì bạn đã quen khung pyo3 + maturin ở fast-astar, mình rút gọn còn 3 bước thực chiến:

Bước 1: Khởi tạo fast-vec + viết Parallel Text Chunker (cắt hàng nghìn tài liệu thành các chunk có overlap và lọc trùng song song bằng rayon).

Bước 2: Viết Top-K Cosine Similarity Search song song đa nhân (nhả GIL, tìm kiếm trên hàng chục nghìn vector f32).

Bước 3: Đóng gói thành #[pyclass] VectorIndex (lưu vector đã chuẩn hóa L2 trực tiếp trong RAM của Rust để truy vấn nhiều lần không tốn phí copy qua FFI).

# ---
6. Build .pyd và chạy thử
PowerShell


maturin develop --release
python bench_chunk.py

# ---
Vì mục tiêu của Tầng 5 (FFI) không phải viết file .exe chạy độc lập, mà là viết thư viện tăng tốc (.pyd / .so) để Python import và gọi trực tiếp (giống cách numpy, pydantic-core, polars hay ruff được viết bằng C/Rust bên dưới nhưng dùng bằng Python bên trên).

Code Rust (src/lib.rs): Đóng vai trò là lõi tính toán (engine), biên dịch ra file nhị phân fast_vec.pyd (không có hàm main()).

Code Python (bench_chunk.py): Đóng vai trò là chương trình gọi thư viện để kiểm chứng import fast_vec chạy đúng và đo tốc độ đối chiếu với Python thuần.

2. Tại sao cần pyproject.toml?
Cargo.toml chỉ nói cho Rust/Cargo biết cách biên dịch code Rust thành thư viện động (cdylib).

pyproject.toml là file cấu hình chuẩn của hệ sinh thái Python (giống package.json của Node.js). Nó báo cho maturin và pip biết:

Dùng maturin làm trình build (build-backend = "maturin").

Tên gói Python là fast-vec, hỗ trợ Python từ 3.9 trở lên.

Bật cờ pyo3/extension-module để đóng gói file .pyd đúng chuẩn CPython mà không link sai thư viện.
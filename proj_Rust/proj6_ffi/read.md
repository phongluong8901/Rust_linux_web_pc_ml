Tầng 5: FFI & no_std, đây là vài gợi ý project thực chiến nhất để làm rõ sức mạnh của cả 2 nhánh:

Nhóm 1: Rust-Powered Python Native Extension (pyo3 + maturin)
Mục tiêu: Đóng gói file .pyd (Windows) / .so (Linux) cho Python import trực tiếp, giải phóng GIL để chạy đa luồng thật bằng rayon, và benchmark so tốc độ trực tiếp với Python thuần.

Gợi ý 1 — fast-astar (Lõi A Pathfinding & Raycast cho Python):* Viết thuật toán tìm đường A* trên bản đồ lưới 2D + tính tia quét vật cản (LiDAR raycast) bằng Rust, hỗ trợ chạy song song nhiều đường đi cùng lúc khi nhả GIL. Rất dễ thấy tốc độ vọt lên 50–100x so với Python thuần.

Gợi ý 2 — fast-vec (Text Chunker & Vector Cosine Search cho AI/RAG): Viết bộ cắt văn bản (chunking), lọc trùng và tìm kiếm Top-K Cosine Similarity trên hàng chục nghìn vector f32 song song bằng rayon + SIMD, trả kết quả thẳng về Python.

Gợi ý 3 — fast-jsonl (Bộ lọc & thống kê file JSONL/Log hàng trăm MB): Đọc file lớn, parse song song nhiều nhân CPU và trả về bảng tổng hợp cho Python.

Nhóm 2: Bare-Metal Async Firmware (no_std + embassy)
Mục tiêu: Không dùng std, không dùng heap (malloc), không cần FreeRTOS — nhưng vẫn chạy nhiều tác vụ đồng thời bằng async/await với kích thước firmware siêu nhỏ.

Gợi ý 1 — embassy-telemetry (Chạy trên mạch thật ESP32-S3 hoặc STM32H7): Chạy 3 task async song song trên 1 nhân vi điều khiển:

Xuất xung PWM điều khiển LED/servo theo chu kỳ chính xác.

Đọc dữ liệu cảm biến/nút nhấn qua I2C/GPIO không bị block.

Gửi gói tin trạng thái qua UART hoặc Wi-Fi (trên ESP32).

Gợi ý 2 — nostd-proto (Thư viện giao tiếp nhị phân no_std + heapless): Nếu chưa muốn cắm mạch ngay, viết một bộ đóng gói/giải mã khung truyền UART/CAN có kiểm tra CRC hoàn toàn no_std (0 cấp phát heap), chạy unit test ngay trên PC và sẵn sàng nhúng thẳng vào firmware STM32/ESP32.


# ---
mkdir fast-astar
cd fast-astar

python -m venv .venv
.\.venv\Scripts\Activate.ps1
pip install maturin

- 
mkdir fast-vec
cd fast-vec
mkdir src

- 
mkdir fast-jsonl
cd fast-jsonl
mkdir src
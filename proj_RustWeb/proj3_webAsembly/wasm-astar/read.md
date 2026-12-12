Làm thêm project wasm-astar (Tìm đường A* tương tác trên lưới <canvas>).

Điểm khác biệt giúp bạn hiểu sâu WebAssembly hơn so với wasm-studio:

wasm-studio chỉ dùng hàm rời (pub fn): mỗi lần gọi là JS copy cả mảng pixel sang Rust rồi copy ngược lại.

wasm-astar dùng struct có trạng thái (#[wasm_bindgen] pub struct): dữ liệu bản đồ nằm cố định luôn trong bộ nhớ RAM của WASM, phía JS chỉ giữ một biến tham chiếu (handle) để gọi các method như toggle_wall(), find_path() mà không phải copy đi copy lại toàn bộ bản đồ.

Lộ trình 3 bước:

Bước 1: Tạo Grid struct trong Rust WASM, nối với <canvas> để vẽ/xóa tường bằng chuột.

Bước 2: Viết thuật toán A* Pathfinding trong Rust, tìm đường ngắn nhất từ điểm Start (xanh) đến Goal (đỏ) và đo tốc độ (ms).

Bước 3: Bật chế độ tìm đường realtime khi đang kéo chuột vẽ tường + tạo bản đồ ngẫu nhiên lưới lớn (100×100).

# --- run
wasm-pack build --target web

python -m http.server 8089 --bind 127.0.0.1
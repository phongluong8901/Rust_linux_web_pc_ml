- Nhóm 3: WebAssembly — Chạy Rust trên Trình duyệt (wasm-bindgen + wasm-pack)
Biên dịch code Rust thành file .wasm để JavaScript/HTML gọi trực tiếp ngay trên máy người dùng (không cần server).

Gợi ý 5 — wasm-studio (Bộ xử lý ảnh / thuật toán ngay trên Browser): Viết hàm xử lý ảnh (grayscale, blur, edge detection) hoặc chạy lại chính thuật toán A* Pathfinding bạn đã làm sang .wasm, gọi từ một trang HTML/JS đơn giản để thấy tốc độ xử lý trực tiếp trên trình duyệt.

# ---
Bước 1: Cài đặt wasm-pack, biên dịch .wasm & gọi từ trình duyệt
1. Cài target WebAssembly và wasm-pack (chỉ cần chạy 1 lần)
PowerShell


rustup target add wasm32-unknown-unknown
cargo install wasm-pack

2. Tạo project dạng thư viện (--lib)
PowerShell


cargo new --lib wasm-studio
cd wasm-studio


# --- Biên dịch sang WebAssembly
wasm-pack build --target web

# ---
Vì máy bạn đã có sẵn bộ biên dịch GCC của MSYS2 (C:\msys64\ucrt64\bin), cách nhanh nhất là chuyển toolchain mặc định của rustup sang gnu rồi build lại:

PowerShell


# 1. Đảm bảo dùng rustup/cargo của .cargo\bin
$env:Path = "$env:USERPROFILE\.cargo\bin;$env:Path"

# 2. Chuyển toolchain sang gnu (dùng sẵn gcc của MSYS2, không cần cài Visual Studio)
rustup toolchain install stable-x86_64-pc-windows-gnu
rustup default stable-x86_64-pc-windows-gnu
rustup target add wasm32-unknown-unknown

# 3. Xóa cache build cũ và biên dịch lại sang WASM
cargo clean
wasm-pack build --target web

Nếu build xanh và sinh ra thư mục pkg/, chạy tiếp server tĩnh để test index.html:

PowerShell


python -m http.server 8080


# ---
Làm thêm project wasm-astar (Tìm đường A* tương tác trên lưới <canvas>).

Điểm khác biệt giúp bạn hiểu sâu WebAssembly hơn so với wasm-studio:

wasm-studio chỉ dùng hàm rời (pub fn): mỗi lần gọi là JS copy cả mảng pixel sang Rust rồi copy ngược lại.

wasm-astar dùng struct có trạng thái (#[wasm_bindgen] pub struct): dữ liệu bản đồ nằm cố định luôn trong bộ nhớ RAM của WASM, phía JS chỉ giữ một biến tham chiếu (handle) để gọi các method như toggle_wall(), find_path() mà không phải copy đi copy lại toàn bộ bản đồ.

cargo new --lib wasm-astar
cd wasm-astar
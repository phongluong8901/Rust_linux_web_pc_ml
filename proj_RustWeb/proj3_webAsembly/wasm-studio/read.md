# ---
Đây là project wasm-studio (Nhóm 3 — WebAssembly): biên dịch code Rust thành file .wasm để chạy trực tiếp trên trình duyệt (không cần server), dùng cho các tác vụ nặng như lọc ảnh trên <canvas> hoặc chạy thuật toán A* với tốc độ gần như native.

Thật ra bản thân project rất gọn — file src/lib.rs nãy giờ chỉ có đúng 2 hàm (~15 dòng code). Lý do nó rắc rối mấy bước vừa rồi hoàn toàn không phải do code hay WebAssembly, mà do xung đột môi trường Windows (chỉ bị đúng 1 lần đầu):

Máy có sẵn 2 bản rustc (của MSYS2 và của rustup), nên lệnh build bị gọi nhầm bản không có WebAssembly.

Đổi sang rustup thì nó mặc định dùng msvc (đòi Visual Studio link.exe), trong khi máy bạn đang có sẵn GCC của MSYS2 nên phải chuyển sang gnu.

# ---
Rust → .wasm (pkg/wasm_studio_bg.wasm): Code Rust của bạn được biên dịch thành mã nhị phân WebAssembly và chạy trực tiếp bên trong trình duyệt (Chrome/Edge) của người dùng, không cần server tính toán.

File .js (pkg/wasm_studio.js): Chỉ là lớp "keo dán" (wrapper) do wasm-pack tự sinh ra. Nó giúp index.html nạp file .wasm vào bộ nhớ trình duyệt và chuyển đổi dữ liệu (chuỗi, mảng pixel) qua lại giữa JavaScript và Rust.

Python (python -m http.server 8088): Chỉ làm nhiệm vụ phát file tĩnh (gửi index.html, .js, .wasm cho trình duyệt tải về) vì trình duyệt chặn nạp .wasm nếu mở trực tiếp bằng đường dẫn file://. Sau khi trình duyệt tải xong trang, bạn tắt hẳn Python đi thì các nút lọc ảnh trên web vẫn chạy bình thường. Thực tế khi deploy, chỗ này sẽ thay bằng Nginx, GitHub Pages hoặc Cloudflare Pages chứ không dùng Python.

Nói ngắn gọn: project này biến Rust thành thư viện chạy trực tiếp trên trình duyệt web

# ---
ự khác biệt cốt lõi nằm ở nơi code chạy và quyền truy cập hệ thống:Tiêu chíKhông dịch ra WASM (Native — cargo build)Dịch ra WASM (wasm-pack build)Sản phẩm đầu raFile thực thi .exe (Windows), binary (Linux) hoặc thư viện .dll/.soFile .wasm + lớp keo .jsChạy ở đâu?Chạy trực tiếp trên máy chủ (Server), PC, hoặc mạch nhúngChạy bên trong trình duyệt (Chrome, Edge, Safari) trên máy người dùngQuyền truy cậpToàn quyền với OS: đọc/ghi ổ cứng, mở cổng mạng TCP/HTTP, kết nối SQLite, đa luồng thậtBị nhốt trong sandbox bảo mật: không tự đọc file ổ cứng, không tự mở cổng mạng; muốn làm gì phải gọi qua JS/API trình duyệtTính di độngPhụ thuộc OS & CPU (build trên Windows không mang sang Linux chạy được)Build 1 lần, chạy trên mọi máy (Windows, Mac, Linux, điện thoại) miễn có trình duyệtTải xử lýĐổ lên CPU/RAM của ServerĐổ sang CPU/RAM của máy người dùng (server rảnh tay, không tốn băng thông gửi ảnh/file nặng lên server)

# ---
Về tốc độ và hiệu năng, Rust WASM nằm ở giữa: chậm hơn một chút so với Rust Native, nhưng nhanh và ổn định hơn nhiều so với JavaScript thuần ở các tác vụ tính toán nặng.

1. Rust WASM vs. Rust Native (cargo build --release)
Tốc độ tính toán: WASM thường đạt khoảng 70% – 90% tốc độ của Native (chậm hơn khoảng 10% – 30%).

Tại sao chậm hơn Native?

Kiểm tra an toàn (Sandbox): Trình duyệt phải kiểm tra giới hạn bộ nhớ để code WASM không đọc/ghi bậy ra ngoài vùng được cấp.

Giới hạn tập lệnh CPU: Native tận dụng tối đa các tập lệnh tăng tốc phần cứng (như AVX2, AVX-512), còn WASM hiện chủ yếu dừng ở chuẩn SIMD 128-bit.

Đa luồng phức tạp hơn: Native dùng rayon chia việc ra 8–16 nhân CPU chỉ bằng 1 dòng code; còn WASM trên trình duyệt phải cấu hình Web Workers + SharedArrayBuffer phức tạp hơn nhiều.

2. Rust WASM vs. JavaScript thuần trên trình duyệt
Tác vụ tính toán nặng (lọc ảnh, Sobel, nén file, mã hóa, mô phỏng vật lý): Rust WASM thường nhanh hơn JS từ 2x đến 10x nhờ chạy mã máy đã biên dịch sẵn, không phải vừa chạy vừa dịch (JIT) như JS.

Độ ổn định (không khựng hình): Rust không có Garbage Collector (GC). Khi kéo thanh trượt Threshold 60 lần/giây, JS dễ bị khựng nhẹ mỗi khi trình duyệt dừng lại dọn rác bộ nhớ, còn Rust WASM giữ tốc độ đều tăm tắp.

Điểm yếu — Chi phí qua cầu (JS ↔ WASM): Mỗi lần gọi hàm WASM và truyền mảng byte lớn (như ảnh 4K), dữ liệu phải được copy qua lại giữa bộ nhớ JS và bộ nhớ WASM. Vì vậy:

Nên dùng WASM: Gom việc nặng vào 1 lần gọi (như xử lý cả khung ảnh).

Không nên dùng WASM: Gọi hàng nghìn hàm nhỏ lắt nhắt mỗi giây hoặc chỉ để sửa text/DOM HTML — lúc đó JS thuần sẽ nhanh hơn.
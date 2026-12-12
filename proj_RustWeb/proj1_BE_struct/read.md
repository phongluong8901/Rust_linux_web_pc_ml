- Nhóm 1: Backend API & Hạ tầng (axum + tower + sqlx)
axum hiện là framework chuẩn mực nhất của Rust (cùng đội ngũ làm tokio), tận dụng tốt middleware và chịu tải hàng chục nghìn kết nối đồng thời.

Gợi ý 1 — mini-gateway (API Gateway & Rate Limiter): Viết một Reverse Proxy đứng trước các backend khác (như FastAPI/Node). Tự xử lý định tuyến (routing), giới hạn lưu lượng theo IP/API Key (Token Bucket), xác thực JWT và đo độ trễ request.

Gợi ý 2 — task-api (REST API chuẩn Production với axum + sqlx SQLite): Xây dựng API CRUD đầy đủ, xác thực JWT, kiểm tra câu lệnh SQL ngay lúc biên dịch (compile-time checked queries), phân trang và upload/stream file lớn không tốn RAM.

# ---
axum = "0.8": Web framework (tương đương FastAPI ở Python hoặc Express ở Node.js). Dùng để mở HTTP server, định nghĩa các route (GET, POST...), trích xuất dữ liệu từ request và trả về response.

tokio = { version = "1", features = ["full"] }: Async runtime. Rust không tích hợp sẵn bộ chạy cho async/await, nên cần Tokio để xử lý đa luồng và I/O mạng không bị nghẽn. Cờ features = ["full"] bật toàn bộ tính năng (như macro #[tokio::main], xử lý file, mạng, timer...).

serde = { version = "1.0", features = ["derive"] }: Bộ khung chuyển đổi dữ liệu (Serialize/Deserialize) giữa struct của Rust và các định dạng dữ liệu ngoài. Cờ derive giúp bạn chỉ cần gắn #[derive(Serialize, Deserialize)] lên struct thay vì phải tự viết code chuyển đổi thủ công.

serde_json = "1.0": Phần mở rộng của serde chuyên xử lý định dạng JSON — dùng để đọc JSON từ client gửi lên và chuyển struct Rust thành JSON trả về qua API.

sqlx = { version = "0.8", features = ["runtime-tokio", "sqlite"] }: Thư viện chạy câu lệnh SQL thuần theo kiểu bất đồng bộ (có hỗ trợ kiểm tra lỗi truy vấn).
runtime-tokio: Báo cho sqlx dùng chung runtime với Tokio ở trên.
sqlite: Bật driver để làm việc trực tiếp với cơ sở dữ liệu SQLite

.argon2 = "0.5": Dùng để băm (hash) và kiểm tra mật khẩu theo chuẩn Argon2id (chuẩn bảo mật hiện đại, mạnh hơn bcrypt và chống tấn công dò mật khẩu bằng GPU/ASIC).

Khi đăng ký: Băm mật khẩu người dùng nhập vào thành chuỗi mã hóa một chiều (kèm salt ngẫu nhiên) rồi mới lưu xuống SQLite.

Khi đăng nhập: So sánh mật khẩu người dùng gửi lên với chuỗi hash trong database mà không cần (và không thể) giải mã ngược lại.

jsonwebtoken = "9": Dùng để tạo (sign) và xác thực (verify) JWT (JSON Web Token) cho cơ chế đăng nhập không lưu trạng thái (stateless).

Sau khi đăng nhập đúng: Server dùng jsonwebtoken ký một chuỗi token (chứa thông tin như user_id, thời gian hết hạn exp) bằng một khóa bí mật (secret key) và trả về cho client.

Các request sau đó: Client gửi kèm token này trong header Authorization: Bearer <token>. Server kiểm tra chữ ký và hạn dùng của token để cho phép truy cập các API cần bảo vệ mà không phải hỏi lại mật khẩu.

# ---
- 
cargo new mini-gateway
cd mini-gateway

- 
cargo new task-api
cd task-api
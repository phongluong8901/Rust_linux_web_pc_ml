// 6. Chạy và kiểm tra trên 3 cửa sổ PowerShell
// Cửa sổ 1: cargo run --bin local_app

// Cửa sổ 2: cargo run --bin relay

// Cửa sổ 3: cargo run --bin agent

// Mở trình duyệt truy cập [http://127.0.0.1:8080](http://127.0.0.1:8080) (cổng của Relay):

// Trình duyệt sẽ hiển thị Xin chao tu Localhost:3000 qua duong ham mini-ngrok!.

// Quan sát log ở cả 3 cửa sổ để thấy luồng đi: Browser -> Relay:8080 -> Tunnel:7000 -> Agent -> LocalApp:3000.

// ---
// Sang Bước 2: Multiplexing bằng yamux — chạy hàng trăm request HTTP song song chỉ trên 1 kết nối TCP duy nhất giữa Agent và Relay.

// Ở Bước 1, mỗi lần có 1 request mới là Agent phải mở lại 1 kết nối TCP mới lên Relay (tốn công bắt tay TCP và dễ nghẽn khi trình duyệt tải nhiều ảnh/CSS/JS cùng lúc). Với yamux (giao thức ghép kênh do HashiCorp tạo ra):

// Agent chỉ cần nối lên Relay đúng 1 lần và giữ kết nối đó sống mãi.

// Mỗi khi có khách gọi vào cổng 18080, Relay gọi ctrl.open_stream() để mở một luồng ảo (virtual stream) bên trong đường hầm TCP đó.

// Phía Agent tự động nhận từng luồng ảo qua yamux::into_stream(conn) và đẩy song song vào local_app:3000.

// 4. Chạy và kiểm tra Multiplexing
// Chạy lại 3 cửa sổ PowerShell:

// Cửa sổ 1: cargo run --bin local_app

// Cửa sổ 2: cargo run --bin relay

// Cửa sổ 3: cargo run --bin agent

// Mở trình duyệt tại [http://127.0.0.1:18080](http://127.0.0.1:18080) rồi bấm F5 liên tục (hoặc mở 3–4 tab tải cùng lúc):

// Ở cửa sổ agent, bạn sẽ thấy dòng Da thong duong ham Yamux toi Relay! chỉ xuất hiện đúng 1 lần duy nhất.

// Ở cửa sổ relay, mỗi lần F5 sẽ mở một luồng ảo mới chạy song song trên chính đường hầm đó.

//---
// Sang Bước 3 (bước cuối của mini-ngrok): Mã hóa đường hầm bằng TLS (tokio-rustls + rcgen).

// Lúc này kiến trúc đường hầm sẽ có 2 lớp bọc chồng lên nhau: TCP → TLS (rustls) → Yamux Multiplexing.

// Khi khởi động, relay.rs tự sinh chứng chỉ tự ký (localhost) bằng rcgen và lưu file cert.pem ra thư mục hiện tại.

// Khi agent.rs nối lên cổng 17000, nó đọc cert.pem để xác thực danh tính Relay, bắt tay TLS rồi mới chạy yamux bên trong đường hầm đã mã hóa.

// 4. Chạy và kiểm tra
// Chạy đúng thứ tự để relay sinh cert.pem trước:

// Cửa sổ 1: cargo run --bin local_app

// Cửa sổ 2: cargo run --bin relay (sẽ tự tạo file cert.pem)

// Cửa sổ 3: cargo run --bin agent (sẽ in Da thong duong ham TLS + Yamux toi Relay!)

// Mở [http://127.0.0.1:18080](http://127.0.0.1:18080) và bấm F5 vài lần — toàn bộ lưu lượng giữa Relay và Agent giờ đã được mã hóa TLS và ghép kênh Yamux.

Cả 4 project trong danh sách này đều rất chuẩn để nắm trọn tầng Networking, Async I/O (C10K) và Zero-Copy Parsing bằng Rust.Để kiến thức gối đầu nhau mượt nhất (từ thao tác buffer $\rightarrow$ giao thức văn bản/nhị phân $\rightarrow$ tầng transport hiện đại $\rightarrow$ tầng link/raw packet), bạn nên đi theo thứ tự sau:Thứ tựProjectTrọng tâm kỹ thuậtLưu ý khi làm trên Windows1HTTP/1.1 & WebSocket from Scratchtokio::net::TcpListener, BytesMut, HTTP parser thủ công, SHA-1/Base64 Handshake, WebSocket binary framing & masking.Chạy thuần Rust, không cần cài driver ngoài. Test trực tiếp bằng trình duyệt hoặc wscat.2Mini Redis (mini-redis)Giao thức RESP (zero-copy với bytes), DashMap / Sharded RwLock, tokio::sync::broadcast (PUB/SUB), TTL/EXPIRE và AOF persistence.Chạy thuần Rust. Có thể dùng chính redis-cli hoặc redis-benchmark để stress-test C10K.3P2P File Transfer (QUIC)quinn (QUIC/UDP multiplexing, chống Head-of-Line blocking), tự ký cert TLS (rcgen), chia chunk song song, hash blake3, resume khi rớt mạng.Chạy thuần Rust. Có thể test truyền file tốc độ cao giữa máy Windows và máy Linux/VM trong LAN.4Packet Sniffer (Mini Wireshark)Raw socket / pcap, bóc tách header nhị phân Ethernet $\rightarrow$ IPv4 $\rightarrow$ TCP/UDP bằng bitwise (&, >>) và zero-copy slice.Trên Windows bắt buộc cài Npcap (bật chế độ WinPcap API-compatible) và trỏ LIB tới npcap-sdk khi biên dịch.

# ---
1. rust-hub — Reverse WebSocket Control Server & Agent (từ HTTP/1.1 & WebSocket from Scratch)
Thay vì làm web chat đơn giản, bạn tự viết trung tâm điều khiển máy từ xa (Master-Worker) không dùng framework:

Bài toán thực tế: Quản lý và gửi lệnh điều khiển nhiều máy Windows/Linux chạy sau NAT (worker chủ động kết nối ngược về Master qua WebSocket).

Tính năng thực chiến:

Tự parse raw HTTP/1.1 Upgrade header, kiểm tra X-API-Key ngay ở bước handshake trước khi nâng cấp kết nối.

Tự đóng/mở WebSocket binary/text frame (FIN, Opcode, Masking), xử lý Ping/Pong Heartbeat để phát hiện worker rớt mạng trong vài giây.

Giao thức sự kiện gọn nhẹ: register, exec_task, task_output (stream log real-time). Sau này có thể nối thẳng với win-pty để điều khiển terminal từ xa.

Kỹ thuật lõi: tokio::net::TcpListener, bytes::BytesMut, state machine, SHA-1 + Base64 handshake.

2. kv-broker — In-Memory Telemetry & Event Bus (từ Mini Redis)Thay vì chỉ lưu GET/SET rời rạc, bạn xây dựng bộ đệm trạng thái & đường truyền sự kiện tốc độ cao tương thích chuẩn Redis:Bài toán thực tế: Làm kho lưu trạng thái online/offline của hàng nghìn node/worker (dùng cơ chế EXPIRE làm TTL heartbeat) và làm Pub/Sub Event Bus nhận luồng log cảnh báo từ win-watch đẩy sang dashboard.Tính năng thực chiến:Tự viết bộ parse giao thức RESP zero-copy bằng BytesMut $\rightarrow$ dùng được ngay redis-cli và redis-benchmark để ép tải C10K.Lưu trữ đa luồng không nghẽn cổ chai bằng Sharded RwLock / DashMap.Hỗ trợ EXPIRE (dọn key hết hạn chủ động + bị động), PUBLISH/SUBSCRIBE qua tokio::sync::broadcast, và AOF (Append-Only File) để khôi phục dữ liệu khi sập nguồn.Kỹ thuật lõi: tokio, bytes, DashMap, async file I/O.

3. quic-beam — Công cụ truyền file/model P2P siêu tốc qua QUIC (từ P2P File Transfer)
Thay vì gửi 1 file nhỏ thử nghiệm, bạn làm CLI chuyển file lớn (model AI, backup, log) giữa máy Windows và máy Linux nhanh hơn SCP/HTTP:

Bài toán thực tế: Đẩy file nặng hàng GB qua mạng LAN hoặc VPN không ổn định mà không bị đứt gánh giữa đường.

Tính năng thực chiến:

Chạy trên nền QUIC (quinn) — tận dụng multiplexing trên UDP, mở nhiều stream song song để bắn các chunk file cùng lúc, loại bỏ hoàn toàn Head-of-Line blocking của TCP.

Tự sinh chứng chỉ TLS bằng rcgen (mã hóa đầu cuối mặc định).

Băm từng chunk bằng blake3 để kiểm tra toàn vẹn dữ liệu và hỗ trợ Resume (rớt mạng nối lại chỉ gửi tiếp các chunk còn thiếu).

Kỹ thuật lõi: quinn, rcgen, blake3, tokio::fs.

4. net-sentry — Bộ giám sát lưu lượng & phát hiện quét cổng (từ Packet Sniffer)Thay vì chỉ in bảng hex rối mắt, bạn biến nó thành cảm biến mạng (Mini-NIDS) đi cặp với win-watch (HIDS):Bài toán thực tế: Bắt gói tin trực tiếp từ card mạng, bóc tách cấu trúc nhị phân để phát hiện kết nối bất thường theo thời gian thực.Tính năng thực chiến:Bóc tách zero-copy từ lát cắt byte thô (&[u8]): Ethernet Header (14B) $\rightarrow$ IPv4 Header (IHL bitwise) $\rightarrow$ TCP/UDP Header.Trích xuất tên miền từ gói tin DNS Query (UDP port 53) để biết máy đang phân giải domain nào.Phát hiện hành vi Port Scan (đếm số lượng gói TCP SYN bắn vào nhiều port khác nhau từ cùng một IP trong cửa sổ thời gian ngắn) và xuất log cảnh báo JSONL.Kỹ thuật lõi: pcap (dùng Npcap trên Windows), bitwise operations (&, >>), zero-copy parsing.

# --- 
cargo new kv-broker
cd kv-broker

cargo new quic-beam
cd quic-beam

cargo new net-sentry
cd net-sentry
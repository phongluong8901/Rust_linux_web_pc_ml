Lộ trình nhánh Rust Protocol được chia thành 6 nhóm đi từ tầng giao vận (TCP/UDP/QUIC), Web/RPC, IoT đến hệ thống phân tán và tunneling. Mỗi dự án đều có thể chạy độc lập trên Windows/Linux và kiểm chứng trực tiếp bằng client chuẩn (curl, redis-cli, mosquitto_pub...).

- Nhóm 1: Tầng Giao vận & Đóng gói khung (Transport, Framing & TLS)
Nắm vững cách biến luồng byte thô thành gói tin có cấu trúc, mã hóa và đa luồng không nghẽn cổ chai.
custom-frame-codec (tokio + tokio-util + bytes): Tự thiết kế giao thức nhị phân (Header: Magic + Version + Type + Length + CRC32 + Payload), cài đặt Encoder/Decoder chống dính gói (TCP sticky packets), kèm cơ chế Heartbeat (Ping/Pong).
mtls-echo-proxy (tokio-rustls + rcgen): Tự sinh chứng chỉ CA/Client/Server bằng rcgen, dựng TCP Proxy xác thực 2 chiều (mTLS — TLS 1.3) để chỉ các client có chứng chỉ hợp lệ mới được kết nối.
quic-multistream (quinn + rcgen): Truyền tải dữ liệu qua QUIC (UDP + TLS 1.3), mở đồng thời nhiều stream độc lập trên cùng 1 kết nối (tránh Head-of-Line blocking) và gửi thêm gói Datagram không tin cậy.

- Nhóm 2: Web & Giao thức Thời gian thực (HTTP/1.1 → HTTP/3, WS, SSE)
Hiểu sâu bản chất giao thức web thay vì chỉ gọi framework.
http1-from-scratch (tokio): Tự viết HTTP/1.1 Server từ TcpListener thuần: parse Request Line/Headers, hỗ trợ Keep-Alive, Chunked Transfer Encoding và phục vụ file tĩnh.
realtime-pubsub-hub (axum / tokio-tungstenite): Kết hợp WebSocket (2 chiều) và SSE — Server-Sent Events (1 chiều đẩy sự kiện), quản lý room, broadcast không chặn (non-blocking) và xử lý backpressure khi client đọc chậm.
http3-webtransport-lab (quinn + h3 + h3-quinn): Dựng server HTTP/3 thuần Rust, đo benchmark độ trễ so với HTTP/1.1 & HTTP/2 và thử nghiệm luồng WebTransport.

- Nhóm 3: RPC & Tuần tự hóa Hiệu năng cao (gRPC, JSON-RPC, Zero-Copy)
Giao tiếp giữa các microservice, tiến trình cục bộ (IPC) và công cụ AI/Editor.
grpc-stream-service (tonic + prost): Định nghĩa .proto và dựng đủ 4 kiểu gRPC (Unary, Server Streaming, Client Streaming, Bidirectional Streaming) kèm Interceptor kiểm tra JWT/API Key.
jsonrpc-ipc-server (tokio + serde_json): Hiện thực chuẩn JSON-RPC 2.0 (nền tảng của LSP và MCP) chạy qua stdio hoặc Named Pipe (Windows) / Unix Domain Socket (Linux).
zero-copy-rpc (rkyv + tokio): Xây dựng RPC nhị phân dùng Zero-Copy Deserialization — đọc trực tiếp struct từ buffer mạng mà không cần cấp phát bộ nhớ hay giải mã trung gian.

- Nhóm 4: Giao thức IoT, Nhúng & Công nghiệp (MQTT, CoAP, Modbus)
Rất thực dụng nếu kết nối với ESP32, STM32, Orange Pi hoặc thiết bị công nghiệp.
mini-mqtt-broker (tokio + bytes): Tự viết MQTT v3.1.1 Broker xử lý các gói CONNECT, PUBLISH, SUBSCRIBE, PINGREQ, hỗ trợ QoS 0/1 và khớp topic wildcard (+, #) — test trực tiếp bằng mosquitto_pub/mosquitto_sub hoặc ESP32.
coap-udp-server (tokio::net::UdpSocket): Hiện thực CoAP (Constrained Application Protocol — "HTTP thu nhỏ trên UDP") hỗ trợ gói Confirmable/Non-confirmable và cơ chế Observe cho cảm biến.
modbus-tcp-gateway (tokio): Viết Modbus TCP Client/Server (MBAP Header + PDU) hỗ trợ các function code phổ biến (FC03 đọc Holding Registers, FC06/FC16 ghi thanh ghi).

- Nhóm 5: Giao thức Dữ liệu, Phân tán & P2P (RESP, Raft, Gossip)
Mô phỏng lõi giao thức của các cơ sở dữ liệu và mạng ngang hàng hiện đại.
mini-redis-resp (tokio + bytes): Hiện thực giao thức RESP2 (Redis Serialization Protocol) với các lệnh PING, SET, GET, EXPIRE, LPUSH, PUBLISH — dùng chính redis-cli kết nối vào server Rust của bạn.
mini-raft-kv (tokio + serde): Cụm Key-Value 3–5 node chạy thuật toán đồng thuận Raft (Leader Election, AppendEntries Heartbeat, Log Replication) qua TCP.
p2p-gossip-mesh (libp2p): Mạng P2P phi tập trung tự tìm kiếm node trong LAN (mDNS), định tuyến bảng băm phân tán (Kademlia DHT) và lan truyền tin nhắn bằng Gossipsub.

- Nhóm 6: Proxy, Tunneling & Điều khiển từ xa (SOCKS5, Reverse Tunnel, SSH)
Ứng dụng trực tiếp vào hạ tầng mạng, vượt NAT và quản trị máy từ xa.
socks5-proxy (tokio): Hiện thực SOCKS5 Proxy chuẩn RFC 1928 (Handshake, Username/Password auth, CONNECT TCP và UDP ASSOCIATE).
mini-ngrok-tunnel (tokio + yamux): Tạo Reverse Tunnel (tương tự ngrok/frp): ghép nhiều luồng TCP từ người dùng bên ngoài đi ngược qua 1 kết nối TCP/TLS duy nhất vào máy local sau NAT.
ssh-remote-runner (russh): Viết SSH Client/Server thuần Rust để mở phiên thực thi lệnh từ xa không cần gọi binary ssh của hệ điều hành.

- Nhóm 7: Hạ tầng Mạng Lõi & Khám phá (DNS, NTP, ICMP)
Hiểu sâu cách mạng Internet tự định vị, đồng bộ thời gian và chẩn đoán kết nối ở mức gói tin nhị phân.
mini-dns-server (tokio::net::UdpSocket + bytes): Tự parse và encode gói tin DNS (RFC 1035), xử lý nén tên miền (label compression), lưu cache theo TTL và forward truy vấn lên 1.1.1.1 / 8.8.8.8 — test trực tiếp bằng nslookup hoặc dig.
ntp-time-client (tokio + byteorder): Hiện thực NTPv4 qua UDP để đồng bộ thời gian chính xác tới mili-giây, tự tính độ trễ khứ hồi (round-trip delay) và độ lệch đồng hồ (clock offset).
icmp-ping-traceroute (socket2 / pnet): Dùng Raw Socket tự tạo gói ICMP Echo Request/Reply, tính IPv4/ICMP Checksum thủ công và tăng dần TTL để dựng công cụ traceroute.

- Nhóm 8: Truyền phát Đa phương tiện & WebRTC (RTP, RTSP, WebRTC)
Truyền tải hình ảnh, âm thanh và dữ liệu thời gian thực độ trễ cực thấp.
rtp-video-streamer (tokio + bytes): Đóng gói khung hình H.264/MJPEG thành các gói RTP (Real-time Transport Protocol) qua UDP, quản lý Sequence Number, Timestamp và phân mảnh gói lớn (FU-A).
mini-rtsp-server (tokio): Hiện thực giao thức điều khiển luồng camera RTSP (OPTIONS, DESCRIBE trả về SDP, SETUP, PLAY, TEARDOWN) — mở xem luồng video trực tiếp bằng VLC.
webrtc-datachannel-peer (webrtc + tokio): Thiết lập kết nối P2P xuyên NAT qua ICE/STUN/TURN, trao đổi SDP Signaling và truyền dữ liệu nhị phân độ trễ thấp qua WebRTC DataChannel.

- Nhóm 9: Wire Protocol của Database & Message Broker (NATS, Postgres, Kafka)
Tự viết giao thức tầng mạng của các hệ thống lưu trữ và hàng đợi thực tế, dùng thẳng client chính chủ để kết nối.
mini-nats-server (tokio + bytes): Tự viết NATS broker (giao thức text siêu nhẹ: INFO, CONNECT, PUB, SUB, MSG, PING/PONG, Queue Groups) — nổi tiếng về tốc độ xử lý hàng triệu message/giây.
pgwire-mock-db (tokio + bytes): Hiện thực PostgreSQL Wire Protocol v3 (StartupMessage, Query, RowDescription, DataRow, ReadyForQuery) — dùng chính psql kết nối vào server Rust của bạn.
mini-kafka-broker (tokio + bytes): Mô phỏng giao thức nhị phân của Kafka (ApiVersions, Metadata, Produce, Fetch) gắn với Append-Only Log trên đĩa.

- Nhóm 10: VPN, Mật mã Giao vận & Mạng Tầng Thấp (Noise, TUN/TAP, L2/L3)
Đi xuống tầng hệ điều hành, card mạng ảo và tự xây kênh mã hóa đầu cuối.
noise-encrypted-chat (snow + tokio): Hiện thực bắt tay mật mã Noise Protocol Framework (nền tảng của WireGuard và WhatsApp) để tự dựng kênh truyền mã hóa đầu cuối không cần chứng chỉ X.509 phức tạp.
mini-vpn-tun (tun + tokio + snow): Tạo card mạng ảo TUN (Layer 3), bắt gói IP thô từ hệ điều hành, mã hóa rồi đẩy qua UDP sang máy bên kia (mô hình WireGuard thu nhỏ).
packet-sniffer-l2 (pnet / pcap): Bắt và giải mã trực tiếp frame Ethernet (L2) → IPv4/IPv6 (L3) → TCP/UDP (L4) ngay từ card mạng, lọc theo cổng/IP tương tự tcpdump.

- Nhóm 11: Giao thức Ứng dụng Kinh điển & Hệ thống Tệp Mạng (SMTP, FTP, WebDAV)
Luyện kỹ năng viết máy trạng thái (State Machine) phức tạp và quản lý đa kênh kết nối.
mini-smtp-server (tokio): Hiện thực máy chủ nhận email SMTP (RFC 5321: EHLO, MAIL FROM, RCPT TO, DATA, STARTTLS) lưu thư ra file .eml cục bộ để test hệ thống gửi mail.
ftp-server-async (tokio): Viết FTP Server tách biệt 2 kết nối song song: Control Channel (port 21) và Data Channel (PASV), hỗ trợ USER/PASS, LIST, RETR, STOR.
webdav-file-server (hyper / axum): Mở rộng HTTP với các phương thức WebDAV (PROPFIND, MKCOL, MOVE, COPY, LOCK) để mount thư mục Rust thành một ổ đĩa mạng ngay trên Windows Explorer.

- Nhóm 12: Giao thức Phần cứng, Robot & Edge (Serial/COBS, MAVLink, Zenoh)
Cầu nối giao tiếp tin cậy giữa PC, vi điều khiển và hệ thống robot phân tán.
cobs-serial-protocol (tokio-serial + cobs): Thiết kế giao thức nhị phân qua UART/Serial giao tiếp với vi điều khiển, dùng mã hóa COBS (Consistent Overhead Byte Stuffing) + CRC16 để không bao giờ bị lệch khung gói tin.
mavlink-telemetry-hub (tokio + bytes): Đóng gói và giải mã MAVLink v2 (chuẩn giao tiếp của drone/robot tự hành) qua UDP/Serial: đọc gói HEARTBEAT, ATTITUDE, GPS_RAW_INT và gửi lệnh điều khiển.
zenoh-edge-pubsub (zenoh): Dựng mạng Pub/Sub và Distributed Query bằng Zenoh (giao thức độ trễ cực thấp thế hệ mới dùng thay thế/bổ trợ DDS trong ROS 2 và Edge IoT).

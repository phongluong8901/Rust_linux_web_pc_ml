- Nhóm 9: Wire Protocol của Database & Message Broker (NATS, Postgres, Kafka)
Tự viết giao thức tầng mạng của các hệ thống lưu trữ và hàng đợi thực tế, dùng thẳng client chính chủ để kết nối.
mini-nats-server (tokio + bytes): Tự viết NATS broker (giao thức text siêu nhẹ: INFO, CONNECT, PUB, SUB, MSG, PING/PONG, Queue Groups) — nổi tiếng về tốc độ xử lý hàng triệu message/giây.
pgwire-mock-db (tokio + bytes): Hiện thực PostgreSQL Wire Protocol v3 (StartupMessage, Query, RowDescription, DataRow, ReadyForQuery) — dùng chính psql kết nối vào server Rust của bạn.
mini-kafka-broker (tokio + bytes): Mô phỏng giao thức nhị phân của Kafka (ApiVersions, Metadata, Produce, Fetch) gắn với Append-Only Log trên đĩa.

# ---
cargo new mini-nats-server
cd mini-nats-server

- 
cargo new pgwire-mock-db
cd pgwire-mock-db

- 
cargo new mini-kafka-broker
cd mini-kafka-broker
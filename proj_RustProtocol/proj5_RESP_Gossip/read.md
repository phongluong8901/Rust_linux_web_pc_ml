- Nhóm 5: Giao thức Dữ liệu, Phân tán & P2P (RESP, Raft, Gossip)
Mô phỏng lõi giao thức của các cơ sở dữ liệu và mạng ngang hàng hiện đại.
mini-redis-resp (tokio + bytes): Hiện thực giao thức RESP2 (Redis Serialization Protocol) với các lệnh PING, SET, GET, EXPIRE, LPUSH, PUBLISH — dùng chính redis-cli kết nối vào server Rust của bạn.
mini-raft-kv (tokio + serde): Cụm Key-Value 3–5 node chạy thuật toán đồng thuận Raft (Leader Election, AppendEntries Heartbeat, Log Replication) qua TCP.
p2p-gossip-mesh (libp2p): Mạng P2P phi tập trung tự tìm kiếm node trong LAN (mDNS), định tuyến bảng băm phân tán (Kademlia DHT) và lan truyền tin nhắn bằng Gossipsub.

# ---
cargo new mini-redis-resp
cd mini-redis-resp

- 
cargo new mini-raft-kv
cd mini-raft-kv

- 
cargo new p2p-gossip-mesh
cd p2p-gossip-mesh
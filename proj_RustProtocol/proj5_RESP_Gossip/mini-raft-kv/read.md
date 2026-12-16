Sang Project 2 của Nhóm 5 (Giao thức Dữ liệu, Phân tán & P2P): mini-raft-kv (tokio + serde) — dựng cụm Key-Value 3 node chạy thuật toán đồng thuận Raft thuần Rust qua TCP.
Lộ trình 3 bước cho mini-raft-kv:
Bước 1: Dựng hạ tầng RPC giữa các node qua TCP (serde_json NDJSON), hiện thực Leader Election (RequestVote / RequestVoteResp), Election Timeout ngẫu nhiên và Heartbeat (AppendEntries rỗng) cho cụm 3 node.
Bước 2: Bổ sung Log Replication & State Machine (Key-Value) — Client gửi lệnh SET/GET, Leader ghi log, sao chép sang các Follower, đạt đa số (Quorum 2/3) thì commit và áp dụng vào bảng KV.
Bước 3: Hoàn thiện Client Redirect (gọi vào Follower sẽ chỉ về đúng Leader) và Catch-up Log khi một node bị tắt rồi bật lại.
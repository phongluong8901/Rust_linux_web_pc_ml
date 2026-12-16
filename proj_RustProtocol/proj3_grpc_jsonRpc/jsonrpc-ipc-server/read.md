Sang Project 2 của Nhóm 3 (RPC & Tuần tự hóa Hiệu năng cao): jsonrpc-ipc-server (tokio + serde_json) — hiện thực chuẩn JSON-RPC 2.0 (nền tảng của LSP và MCP) chạy qua stdio và Windows Named Pipe / Unix Domain Socket.
Lộ trình 3 bước cho jsonrpc-ipc-server:
Bước 1: Xây dựng lõi JSON-RPC 2.0 (Request, Response, Notification không trả lời, các mã lỗi chuẩn -32700, -32600, -32601, -32602) chạy qua stdio (mỗi dòng 1 JSON — giống cơ chế MCP).
Bước 2: Hỗ trợ Batch Request (gửi mảng nhiều lệnh cùng lúc) và Content-Length Framing (Content-Length: N\r\n\r\n{...} — chuẩn khung của LSP).
Bước 3: Nâng cấp tầng truyền tải sang IPC cục bộ bằng Windows Named Pipe (\\.\pipe\jsonrpc-lab) (tự chuyển sang Unix Domain Socket trên Linux) kèm chế độ IPC Client CLI.
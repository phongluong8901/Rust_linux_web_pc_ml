- Nhóm 6: Proxy, Tunneling & Điều khiển từ xa (SOCKS5, Reverse Tunnel, SSH)
Ứng dụng trực tiếp vào hạ tầng mạng, vượt NAT và quản trị máy từ xa.
socks5-proxy (tokio): Hiện thực SOCKS5 Proxy chuẩn RFC 1928 (Handshake, Username/Password auth, CONNECT TCP và UDP ASSOCIATE).
mini-ngrok-tunnel (tokio + yamux): Tạo Reverse Tunnel (tương tự ngrok/frp): ghép nhiều luồng TCP từ người dùng bên ngoài đi ngược qua 1 kết nối TCP/TLS duy nhất vào máy local sau NAT.
ssh-remote-runner (russh): Viết SSH Client/Server thuần Rust để mở phiên thực thi lệnh từ xa không cần gọi binary ssh của hệ điều hành.

# ---
cargo new mini-ngrok-tunnel
cd mini-ngrok-tunnel

- 
cargo new ssh-remote-runner
cd ssh-remote-runner
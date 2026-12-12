- Nhóm 6: WebRTC & Media Streaming (Video/Audio độ trễ thấp)
Rust rất mạnh ở mảng truyền tải media nhờ không có Garbage Collector (không bị khựng hình/drop frame bất ngờ).

Gợi ý 10 — webrtc-stream (webrtc-rs + axum): Viết Signaling Server kết hợp Media Server nhận luồng video (từ file/RTSP/camera) và phát thẳng lên trình duyệt qua WebRTC với độ trễ dưới 200ms.

Gợi ý 11 — p2p-drop (WebRTC DataChannel): Ứng dụng gửi file trực tiếp giữa 2 trình duyệt (giống Snapdrop/PairDrop). Server Rust chỉ làm nhiệm vụ ghép đôi (signaling), dữ liệu truyền thẳng P2P không đi qua server.

# ---

cargo new p2p-drop
cd p2p-drop


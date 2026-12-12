Bắt đầu Nhóm 6 (WebRTC & Media Streaming) với p2p-drop trước để nắm chắc xương sống của WebRTC (Signaling → SDP Offer/Answer → ICE Candidate → DataChannel), xong rồi ta làm tiếp webrtc-stream (đẩy luồng video thật từ webrtc-rs).

Lộ trình 3 bước cho p2p-drop:

Bước 1: Dựng Signaling Server bằng axum WebSocket (chuyển tiếp tín hiệu giữa các tab trong phòng mà không dội ngược lại người gửi).

Bước 2: Kết nối WebRTC P2P (RTCPeerConnection + RTCDataChannel) giữa 2 tab trình duyệt — chat P2P trực tiếp (tắt server Rust vẫn chat bình thường).

Bước 3: Nâng cấp thành gửi file P2P — cắt file thành các mảnh 16KB bắn thẳng qua DataChannel kèm thanh tiến độ và tự tải file về ở tab nhận.


Sang Project 14 (Nhóm 6): webrtc-stream (webrtc-rs + axum).

Khác với p2p-drop (Rust chỉ làm Signaling đứng ngoài), ở project này chính Server Rust sẽ là 1 WebRTC Peer thật sự: tự bắt tay SDP/ICE, tự mở Video Track (VP8) và đẩy luồng hình ảnh độ trễ thấp thẳng lên thẻ <video> của trình duyệt.

Lộ trình 3 bước:

Bước 1: Dựng Rust WebRTC Media Server (webrtc + axum) nhận SDP Offer qua POST /offer, gắn Video Track (VP8), gom đủ ICE Candidate và trả SDP Answer về trình duyệt.

Bước 2: Mở cổng UDP 5004 nhận luồng RTP (VP8) (từ ffmpeg tạo hình test / webcam / RTSP) rồi bơm thẳng vào TrackLocalStaticRTP lên trình duyệt.

Bước 3: Nâng cấp thành Multi-viewer Broadcast — 1 luồng video đầu vào phát đồng thời cho nhiều tab trình duyệt cùng xem.


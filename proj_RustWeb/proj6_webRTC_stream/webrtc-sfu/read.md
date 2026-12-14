Chốt thêm Project 15 (Nhóm 6): webrtc-sfu (Mini SFU Server — giống cơ chế lõi của Zoom / LiveKit) để khép lại trọn vẹn bộ ba kiến trúc WebRTC:

p2p-drop: Trình duyệt ↔ Trình duyệt trực tiếp (P2P).

webrtc-stream: FFmpeg/Camera (UDP) → Rust → Trình duyệt (Ingest Broadcast).

webrtc-sfu: Trình duyệt A phát video → Rust SFU nhận & chuyển tiếp → Trình duyệt B, C, D... cùng xem (có sẵn nút Phát Canvas giả lập Camera nên máy không có webcam vẫn test mượt).

Lộ trình 3 bước:

Bước 1: Dựng đầu Publish (POST /publish) — Trình duyệt đẩy luồng video (Webcam hoặc Canvas động) lên Rust; Rust bắt sự kiện on_track và đọc các gói RTP nhận được.

Bước 2: Dựng đầu Subscribe (POST /subscribe) — Rust chuyển tiếp gói RTP từ Publisher sang TrackLocalStaticRTP để nhiều tab trình duyệt khác xem trực tiếp.

Bước 3: Gửi gói RTCP PLI (Picture Loss Indication) định kỳ từ Rust về Publisher để ép phát Keyframe, giúp người xem mới vào sau lên hình ngay lập tức (không bị màn hình đen).


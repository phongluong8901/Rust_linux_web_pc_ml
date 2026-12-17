- Nhóm 8: Truyền phát Đa phương tiện & WebRTC (RTP, RTSP, WebRTC)
Truyền tải hình ảnh, âm thanh và dữ liệu thời gian thực độ trễ cực thấp.
rtp-video-streamer (tokio + bytes): Đóng gói khung hình H.264/MJPEG thành các gói RTP (Real-time Transport Protocol) qua UDP, quản lý Sequence Number, Timestamp và phân mảnh gói lớn (FU-A).
mini-rtsp-server (tokio): Hiện thực giao thức điều khiển luồng camera RTSP (OPTIONS, DESCRIBE trả về SDP, SETUP, PLAY, TEARDOWN) — mở xem luồng video trực tiếp bằng VLC.
webrtc-datachannel-peer (webrtc + tokio): Thiết lập kết nối P2P xuyên NAT qua ICE/STUN/TURN, trao đổi SDP Signaling và truyền dữ liệu nhị phân độ trễ thấp qua WebRTC DataChannel.

# ---
cargo new rtp-video-streamer
cd rtp-video-streamer

- 
cargo new mini-rtsp-server
cd mini-rtsp-server

- 
cargo new webrtc-datachannel-peer
cd webrtc-datachannel-peer
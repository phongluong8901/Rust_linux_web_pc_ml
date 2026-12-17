// Sang Bước 2 (bước cuối của mini-rtsp-server): gắn bộ phát RTP/MJPEG (RFC 2435) trực tiếp vào lệnh PLAY — tự sinh khung hình RGB động (thanh màu di chuyển ở 15 FPS), nén sang JPEG chuẩn, tách bảng lượng tử hóa (DQT) + dữ liệu quét (SOS) để đóng gói thành các gói RTP (Payload Type 26) bắn tới cổng UDP của Client.

use bytes::{BufMut, BytesMut}; // [M] Đóng gói khung nhị phân RTP Header + RFC 2435 JPEG Header
use jpeg_encoder::{ColorType, Encoder, SamplingFactor}; // [M] Nén khung hình RGB -> Baseline JPEG 4:2:0
use std::collections::HashMap;
use std::env;
use std::error::Error;
use std::net::{IpAddr, SocketAddr}; // [M] Tạo địa chỉ đích UDP từ IP của Client
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration; // [M] Nhịp phát 15 FPS
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream, UdpSocket}; // [M] Socket UDP phát luồng RTP
use tokio::task::JoinHandle; // [M] Quản lý và hủy task phát RTP khi nhận TEARDOWN

static NEXT_SESSION_ID: AtomicU64 = AtomicU64::new(100001);

const VIDEO_W: u16 = 320; // [M] Độ rộng khung hình (phải chia hết cho 8)
const VIDEO_H: u16 = 240; // [M] Độ cao khung hình (phải chia hết cho 8)
const VIDEO_FPS: u32 = 15; // [M] 15 khung hình/giây -> mỗi frame tăng 6000 tick (90kHz / 15)
const MAX_RTP_CHUNK: usize = 1200; // [M] Ngưỡng phân mảnh gói UDP an toàn dưới MTU

#[derive(Debug)]
struct RtspRequest {
    method: String,
    url: String,
    headers: HashMap<String, String>,
}

async fn read_rtsp_request(
    reader: &mut BufReader<tokio::net::tcp::ReadHalf<'_>>,
) -> Result<Option<RtspRequest>, Box<dyn Error + Send + Sync>> {
    let mut request_line = String::new();
    let n = reader.read_line(&mut request_line).await?;
    if n == 0 {
        return Ok(None);
    }

    let parts: Vec<&str> = request_line.trim().split_whitespace().collect();
    if parts.len() < 2 {
        return Err(format!("Dong RTSP khong hop le: {}", request_line.trim()).into());
    }

    let mut headers = HashMap::new();
    loop {
        let mut line = String::new();
        let bytes = reader.read_line(&mut line).await?;
        if bytes == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }

    Ok(Some(RtspRequest {
        method: parts[0].to_string(),
        url: parts[1].to_string(),
        headers,
    }))
}

fn parse_client_rtp_port(transport: &str) -> Option<(u16, u16)> {
    for part in transport.split(';') {
        if let Some(ports) = part.trim().strip_prefix("client_port=") {
            if let Some((rtp, rtcp)) = ports.split_once('-') {
                return Some((rtp.parse().ok()?, rtcp.parse().ok()?));
            }
            let rtp: u16 = ports.parse().ok()?;
            return Some((rtp, rtp + 1));
        }
    }
    None
}

fn build_sdp(server_ip: &str) -> String {
    format!(
        "v=0\r\n\
         o=- 0 0 IN IP4 {server_ip}\r\n\
         s=Rust Mini RTSP Camera\r\n\
         c=IN IP4 {server_ip}\r\n\
         t=0 0\r\n\
         m=video 0 RTP/AVP 26\r\n\
         a=rtpmap:26 JPEG/90000\r\n\
         a=control:track0\r\n"
    )
}

// =========================================================================
// [M] BỘ SINH KHUNG HÌNH & ĐÓNG GÓI RTP/MJPEG CHUẨN RFC 2435
// =========================================================================

// [M] Vẽ 1 khung hình RGB động (nền gradient + ô vuông chạy ngang) và nén sang Baseline JPEG 4:2:0
fn generate_jpeg_frame(frame_idx: u32) -> Vec<u8> {
    let w = VIDEO_W as usize;
    let h = VIDEO_H as usize;
    let mut rgb = vec![0u8; w * h * 3];
    let box_x = ((frame_idx * 8) as usize) % (w - 40);

    for y in 0..h {
        for x in 0..w {
            let i = (y * w + x) * 3;
            let in_box = x >= box_x && x < box_x + 40 && y >= 80 && y < 160;
            if in_box {
                rgb[i] = 255;
                rgb[i + 1] = 220;
                rgb[i + 2] = 40;
            } else {
                rgb[i] = ((x * 255) / w) as u8;
                rgb[i + 1] = ((y * 255) / h) as u8;
                rgb[i + 2] = ((frame_idx * 5) % 255) as u8;
            }
        }
    }

    let mut jpeg_buf = Vec::with_capacity(16_384);
    let mut encoder = Encoder::new(&mut jpeg_buf, 75);
    encoder.set_sampling_factor(SamplingFactor::R_4_2_0); // Khớp RFC 2435 Type = 1
    let _ = encoder.encode(&rgb, VIDEO_W, VIDEO_H, ColorType::Rgb);
    jpeg_buf
}

// [M] Tách bảng lượng tử hóa (DQT Luma + Chroma = 128B) và dữ liệu nén (sau SOS, trước EOI) từ file JPEG
fn extract_jpeg_parts(jpeg: &[u8]) -> Option<(Vec<u8>, &[u8])> {
    let mut qtables = Vec::with_capacity(128);
    let mut i = 2; // Bỏ qua 2 byte SOI (0xFF 0xD8)

    while i + 3 < jpeg.len() {
        if jpeg[i] != 0xFF {
            i += 1;
            continue;
        }
        let marker = jpeg[i + 1];
        let seg_len = u16::from_be_bytes([jpeg[i + 2], jpeg[i + 3]]) as usize;

        if marker == 0xDB {
            // DQT: mỗi bảng gồm 1 byte info + 64 byte hệ số (8-bit precision)
            let mut pos = i + 4;
            let end = (i + 2 + seg_len).min(jpeg.len());
            while pos + 65 <= end {
                qtables.extend_from_slice(&jpeg[pos + 1..pos + 65]);
                pos += 65;
            }
        } else if marker == 0xDA {
            // SOS: dữ liệu entropy bắt đầu ngay sau header SOS và kết thúc trước EOI (0xFF 0xD9)
            let scan_start = i + 2 + seg_len;
            let mut scan_end = jpeg.len();
            if scan_end >= 2 && jpeg[scan_end - 2] == 0xFF && jpeg[scan_end - 1] == 0xD9 {
                scan_end -= 2;
            }
            if qtables.len() == 128 && scan_start < scan_end {
                return Some((qtables, &jpeg[scan_start..scan_end]));
            }
            return None;
        }
        i += 2 + seg_len;
    }
    None
}

// [M] Task phát luồng RTP/MJPEG liên tục qua UDP tới cổng của Client
fn spawn_rtp_mjpeg_streamer(client_ip: IpAddr, client_rtp_port: u16, session_id: u64) -> JoinHandle<()> {
    tokio::spawn(async move {
        let Ok(udp) = UdpSocket::bind("0.0.0.0:0").await else {
            return;
        };
        let dest = SocketAddr::new(client_ip, client_rtp_port);
        let ssrc: u32 = 0x5254_5350 ^ (session_id as u32);
        let ticks_per_frame = 90_000 / VIDEO_FPS;
        let mut seq: u16 = 1;
        let mut timestamp: u32 = 0;
        let mut frame_idx: u32 = 0;

        println!("[RTP/MJPEG] Bat dau phat {VIDEO_W}x{VIDEO_H} @ {VIDEO_FPS} FPS -> {dest}");
        let mut ticker = tokio::time::interval(Duration::from_millis(1000 / VIDEO_FPS as u64));

        loop {
            ticker.tick().await;
            let jpeg = generate_jpeg_frame(frame_idx);
            let Some((qtables, scan_data)) = extract_jpeg_parts(&jpeg) else {
                continue;
            };

            let mut offset = 0usize;
            while offset < scan_data.len() {
                let is_first = offset == 0;
                let max_payload = if is_first { MAX_RTP_CHUNK - 132 } else { MAX_RTP_CHUNK };
                let end = (offset + max_payload).min(scan_data.len());
                let is_last = end == scan_data.len();

                let mut pkt = BytesMut::with_capacity(12 + 8 + 132 + (end - offset));
                // 1. RTP Header 12 byte (V=2, PT=26 JPEG, Marker=1 ở mảnh cuối)
                pkt.put_u8(0x80);
                pkt.put_u8((if is_last { 0x80 } else { 0x00 }) | 26);
                pkt.put_u16(seq);
                pkt.put_u32(timestamp);
                pkt.put_u32(ssrc);

                // 2. RFC 2435 Main JPEG Header (8 byte)
                pkt.put_u8(0); // Type-specific
                pkt.put_u8(((offset >> 16) & 0xFF) as u8); // Fragment Offset (24-bit BE)
                pkt.put_u8(((offset >> 8) & 0xFF) as u8);
                pkt.put_u8((offset & 0xFF) as u8);
                pkt.put_u8(1); // Type = 1 (4:2:0 YCbCr)
                pkt.put_u8(255); // Q = 255 (gửi kèm Quantization Table ở mảnh đầu tiên)
                pkt.put_u8((VIDEO_W / 8) as u8);
                pkt.put_u8((VIDEO_H / 8) as u8);

                // 3. Quantization Table Header (chỉ gửi ở offset == 0)
                if is_first {
                    pkt.put_u8(0); // MBZ
                    pkt.put_u8(0); // Precision = 8-bit
                    pkt.put_u16(qtables.len() as u16); // 128 byte
                    pkt.put_slice(&qtables);
                }

                // 4. Dữ liệu ảnh JPEG đã nén
                pkt.put_slice(&scan_data[offset..end]);
                let _ = udp.send_to(&pkt, dest).await;

                seq = seq.wrapping_add(1);
                offset = end;
            }

            frame_idx = frame_idx.wrapping_add(1);
            timestamp = timestamp.wrapping_add(ticks_per_frame);
        }
    })
}

async fn handle_rtsp_client(mut stream: TcpStream) -> Result<(), Box<dyn Error + Send + Sync>> {
    let peer = stream.peer_addr()?;
    let local_ip = stream.local_addr()?.ip().to_string();
    let session_id = NEXT_SESSION_ID.fetch_add(1, Ordering::Relaxed);
    let mut client_rtp_port: Option<u16> = None;
    let mut stream_task: Option<JoinHandle<()>> = None; // [M] Giữ handle của task phát RTP

    println!("[RTSP SERVER] Ket noi moi tu {peer} (Session={session_id})");

    let (read_half, mut write_half) = stream.split();
    let mut reader = BufReader::new(read_half);

    while let Some(req) = read_rtsp_request(&mut reader).await? {
        let cseq = req.headers.get("cseq").cloned().unwrap_or_else(|| "1".to_string());
        println!("[RTSP <- {peer}] {} {} (CSeq={cseq})", req.method, req.url);

        let response = match req.method.as_str() {
            "OPTIONS" => format!(
                "RTSP/1.0 200 OK\r\n\
                 CSeq: {cseq}\r\n\
                 Public: OPTIONS, DESCRIBE, SETUP, PLAY, TEARDOWN\r\n\r\n"
            ),
            "DESCRIBE" => {
                let sdp = build_sdp(&local_ip);
                format!(
                    "RTSP/1.0 200 OK\r\n\
                     CSeq: {cseq}\r\n\
                     Content-Base: {}/\r\n\
                     Content-Type: application/sdp\r\n\
                     Content-Length: {}\r\n\r\n\
                     {sdp}",
                    req.url.trim_end_matches('/'),
                    sdp.len()
                )
            }
            "SETUP" => {
                let transport = req.headers.get("transport").map(String::as_str).unwrap_or("");
                if let Some((rtp_port, rtcp_port)) = parse_client_rtp_port(transport) {
                    client_rtp_port = Some(rtp_port);
                    println!("[RTSP SETUP] Session={session_id} -> Client UDP RTP={rtp_port}, RTCP={rtcp_port}");
                    format!(
                        "RTSP/1.0 200 OK\r\n\
                         CSeq: {cseq}\r\n\
                         Transport: RTP/AVP;unicast;client_port={rtp_port}-{rtcp_port};server_port=55000-55001\r\n\
                         Session: {session_id}\r\n\r\n"
                    )
                } else {
                    format!("RTSP/1.0 461 Unsupported Transport\r\nCSeq: {cseq}\r\n\r\n")
                }
            }
            "PLAY" => {
                // [M] Khởi chạy task phát RTP/MJPEG thật tới cổng UDP Client đã đăng ký ở bước SETUP
                if stream_task.is_none() {
                    if let Some(rtp_port) = client_rtp_port {
                        stream_task = Some(spawn_rtp_mjpeg_streamer(peer.ip(), rtp_port, session_id));
                    }
                }
                format!(
                    "RTSP/1.0 200 OK\r\n\
                     CSeq: {cseq}\r\n\
                     Range: npt=0.000-\r\n\
                     Session: {session_id}\r\n\r\n"
                )
            }
            "TEARDOWN" => {
                // [M] Dừng task phát RTP ngay khi nhận TEARDOWN
                if let Some(handle) = stream_task.take() {
                    handle.abort();
                }
                println!("[RTSP TEARDOWN] Session={session_id} da dung phat.");
                let resp = format!(
                    "RTSP/1.0 200 OK\r\n\
                     CSeq: {cseq}\r\n\
                     Session: {session_id}\r\n\r\n"
                );
                write_half.write_all(resp.as_bytes()).await?;
                write_half.flush().await?;
                break;
            }
            _ => format!("RTSP/1.0 405 Method Not Allowed\r\nCSeq: {cseq}\r\n\r\n"),
        };

        write_half.write_all(response.as_bytes()).await?;
        write_half.flush().await?;
    }

    // [M] Đảm bảo dừng luồng UDP nếu Client ngắt kết nối đột ngột không gửi TEARDOWN
    if let Some(handle) = stream_task.take() {
        handle.abort();
    }
    println!("[RTSP CLOSED] Ngat ket noi voi {peer} (Session={session_id})");
    Ok(())
}

async fn run_server(addr: SocketAddr) -> Result<(), Box<dyn Error>> {
    let listener = TcpListener::bind(addr).await?;
    println!("[MINI-RTSP SERVER] Dang lang nghe tai rtsp://{addr}/live (RTP/MJPEG 15 FPS)\n");

    loop {
        let (stream, _) = listener.accept().await?;
        tokio::spawn(async move {
            if let Err(e) = handle_rtsp_client(stream).await {
                eprintln!("[RTSP ERR] {e}");
            }
        });
    }
}

// [M] Cập nhật Client test: mở sẵn cổng UDP nhận thật các gói RTP/MJPEG sau khi gửi PLAY
async fn run_test_client(addr: SocketAddr) -> Result<(), Box<dyn Error>> {
    let udp_recv = UdpSocket::bind("127.0.0.1:0").await?;
    let rtp_port = udp_recv.local_addr()?.port();
    let mut stream = TcpStream::connect(addr).await?;
    let url = format!("rtsp://{addr}/live");
    let mut buf = [0u8; 2048];

    let setup_steps = [
        format!("OPTIONS {url} RTSP/1.0\r\nCSeq: 1\r\n\r\n"),
        format!("DESCRIBE {url} RTSP/1.0\r\nCSeq: 2\r\nAccept: application/sdp\r\n\r\n"),
        format!(
            "SETUP {url}/track0 RTSP/1.0\r\nCSeq: 3\r\nTransport: RTP/AVP;unicast;client_port={rtp_port}-{}\r\n\r\n",
            rtp_port + 1
        ),
        format!("PLAY {url} RTSP/1.0\r\nCSeq: 4\r\nSession: 100001\r\n\r\n"),
    ];

    for req in setup_steps {
        stream.write_all(req.as_bytes()).await?;
        let n = stream.read(&mut buf).await?;
        println!("<<< {}", String::from_utf8_lossy(&buf[..n]).lines().next().unwrap_or(""));
    }

    // [M] Đọc thử 10 gói RTP/MJPEG thật trả về trên cổng UDP
    println!("\n[TEST CLIENT] Dang nhan goi RTP/MJPEG tren UDP 127.0.0.1:{rtp_port}...");
    let mut rtp_buf = [0u8; 2048];
    for i in 1..=10 {
        let (n, _) = tokio::time::timeout(Duration::from_secs(2), udp_recv.recv_from(&mut rtp_buf)).await??;
        let pt = rtp_buf[1] & 0x7F;
        let marker = (rtp_buf[1] & 0x80) != 0;
        let seq = u16::from_be_bytes([rtp_buf[2], rtp_buf[3]]);
        let ts = u32::from_be_bytes([rtp_buf[4], rtp_buf[5], rtp_buf[6], rtp_buf[7]]);
        println!("  [RTP #{i:02}] seq={seq} | ts={ts} | PT={pt} (JPEG) | M={} | {n} B", marker as u8);
    }

    // Gửi TEARDOWN kết thúc phiên
    let teardown = format!("TEARDOWN {url} RTSP/1.0\r\nCSeq: 5\r\nSession: 100001\r\n\r\n");
    stream.write_all(teardown.as_bytes()).await?;
    let n = stream.read(&mut buf).await?;
    println!("\n<<< {}", String::from_utf8_lossy(&buf[..n]).lines().next().unwrap_or(""));
    Ok(())
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = env::args().skip(1).collect();
    let mode = args.first().map(String::as_str).unwrap_or("server");
    let addr: SocketAddr = args
        .get(1)
        .map(String::as_str)
        .unwrap_or("127.0.0.1:8554")
        .parse()?;

    match mode {
        "server" => run_server(addr).await?,
        "client" => run_test_client(addr).await?,
        _ => {
            println!("Cach dung:");
            println!("  1) RTSP Server : cargo run -- server [127.0.0.1:8554]");
            println!("  2) Test Client : cargo run -- client [127.0.0.1:8554]");
        }
    }
    Ok(())
}


// 3. Chạy và kiểm tra luồng video
// Terminal 1 (Khởi động RTSP Server):
// cargo run -- server
// Cách 1 — Xem trực tiếp trên VLC: Mở VLC $\rightarrow$ Media $\rightarrow$ Open Network Stream $\rightarrow$ nhập rtsp://127.0.0.1:8554/live $\rightarrow$ Play (sẽ thấy khung hình gradient 320x240 kèm ô vuông vàng di chuyển liên tục ở 15 FPS).
// Cách 2 — Test nhanh trên Terminal 2:
// cargo run -- client

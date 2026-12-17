use bytes::{BufMut, BytesMut}; // Ghi các trường u16/u32 Big-Endian vào gói RTP
use std::env; // Đọc tham số dòng lệnh (sender / receiver)
use std::error::Error; // Kiểu lỗi tổng quát Box<dyn Error>
use std::net::SocketAddr; // Địa chỉ IP:Port UDP
use std::time::Duration; // Chu kỳ khung hình 30 FPS (~33.3ms)
use tokio::net::UdpSocket; // Socket UDP bất đồng bộ

const RTP_VERSION: u8 = 2;      // Phiên bản chuẩn RTP (RFC 3550)
const PT_H264: u8 = 96;         // Payload Type động (96..127) thường dùng cho H.264
const VIDEO_CLOCK_HZ: u32 = 90_000; // Đồng hồ chuẩn 90 kHz cho mọi luồng video RTP
const TARGET_FPS: u32 = 30;     // Tốc độ 30 khung hình/giây -> mỗi frame tăng 3000 tick

// Cấu trúc RTP Header cố định 12 byte (không có CSRC và Extension)
#[derive(Debug, Clone)]
struct RtpHeader {
    version: u8,          // 2 bit: luôn bằng 2
    marker: bool,         // 1 bit (M): bằng 1 ở gói cuối cùng của 1 khung hình video
    payload_type: u8,     // 7 bit (PT): loại codec (96 = H.264)
    sequence_number: u16, // 16 bit: tăng thêm 1 cho mỗi gói UDP gửi đi (dùng phát hiện mất gói)
    timestamp: u32,       // 32 bit: mốc thời gian lấy mẫu theo đồng hồ 90 kHz
    ssrc: u32,            // 32 bit: định danh duy nhất của nguồn phát (Synchronization Source)
}

impl RtpHeader {
    // Mã hóa 12 byte Header + ghép Payload vào thành 1 gói UDP RTP hoàn chỉnh
    fn encode_packet(&self, payload: &[u8]) -> Vec<u8> {
        let mut out = BytesMut::with_capacity(12 + payload.len());
        // Byte 0: V(2)=2 | P(1)=0 | X(1)=0 | CC(4)=0 => 0x80
        out.put_u8(self.version << 6);
        // Byte 1: M(1) | PT(7)
        let m_bit = if self.marker { 0x80 } else { 0x00 };
        out.put_u8(m_bit | (self.payload_type & 0x7F));
        // Byte 2..3: Sequence Number (Big-Endian)
        out.put_u16(self.sequence_number);
        // Byte 4..7: Timestamp (Big-Endian)
        out.put_u32(self.timestamp);
        // Byte 8..11: SSRC (Big-Endian)
        out.put_u32(self.ssrc);
        // Byte 12..: Dữ liệu khung hình (Payload)
        out.put_slice(payload);
        out.to_vec()
    }

    // Giải mã 12 byte đầu của gói UDP thành (RtpHeader, payload_slice)
    fn parse_packet(buf: &[u8]) -> Result<(Self, &[u8]), String> {
        if buf.len() < 12 {
            return Err("Goi RTP qua ngan (< 12 byte)".to_string());
        }
        let version = buf[0] >> 6;
        if version != RTP_VERSION {
            return Err(format!("Phien ban RTP khong hop le: {version}"));
        }
        let csrc_count = (buf[0] & 0x0F) as usize;
        let header_len = 12 + csrc_count * 4;
        if buf.len() < header_len {
            return Err("Goi RTP bi cat cut phan CSRC".to_string());
        }

        let header = Self {
            version,
            marker: (buf[1] & 0x80) != 0,
            payload_type: buf[1] & 0x7F,
            sequence_number: u16::from_be_bytes([buf[2], buf[3]]),
            timestamp: u32::from_be_bytes([buf[4], buf[5], buf[6], buf[7]]),
            ssrc: u32::from_be_bytes([buf[8], buf[9], buf[10], buf[11]]),
        };
        Ok((header, &buf[header_len..]))
    }
}

// =========================================================================
// 1. RTP SENDER (Phát luồng khung hình giả lập 30 FPS qua UDP)
// =========================================================================
async fn run_sender(dest: SocketAddr, total_frames: u32) -> Result<(), Box<dyn Error>> {
    let socket = UdpSocket::bind("0.0.0.0:0").await?;
    let ssrc: u32 = 0x2026_CAFE;
    let ticks_per_frame = VIDEO_CLOCK_HZ / TARGET_FPS; // 90,000 / 30 = 3,000 ticks
    let mut seq: u16 = 1;
    let mut timestamp: u32 = 0;

    println!("[RTP SENDER] Phat {total_frames} frame ({TARGET_FPS} FPS) toi {dest} | SSRC=0x{ssrc:08X}\n");
    let mut interval = tokio::time::interval(Duration::from_millis(1000 / TARGET_FPS as u64));

    for frame_idx in 1..=total_frames {
        interval.tick().await;

        // Giả lập 1 NAL Unit nhỏ (Single NAL Unit Packet): byte đầu 0x65 (IDR Keyframe) hoặc 0x41 (P-Frame)
        let nal_header = if frame_idx % 30 == 1 { 0x65 } else { 0x41 };
        let mut payload = vec![nal_header];
        payload.extend_from_slice(format!("FRAME#{frame_idx:04}-DATA").as_bytes());

        let header = RtpHeader {
            version: RTP_VERSION,
            marker: true, // Gói đơn chứa trọn 1 frame -> bật bit Marker = 1
            payload_type: PT_H264,
            sequence_number: seq,
            timestamp,
            ssrc,
        };

        let packet = header.encode_packet(&payload);
        socket.send_to(&packet, dest).await?;

        if frame_idx % 10 == 1 || frame_idx == total_frames {
            println!(
                "[SEND] frame={frame_idx:03} | seq={seq:04} | ts={timestamp:07} | M=1 | {} byte",
                packet.len()
            );
        }

        seq = seq.wrapping_add(1);
        timestamp = timestamp.wrapping_add(ticks_per_frame);
    }

    println!("\n[RTP SENDER] Hoan tat phat {total_frames} frame.");
    Ok(())
}

// =========================================================================
// 2. RTP RECEIVER (Nhận gói UDP, giải mã Header và theo dõi mất gói)
// =========================================================================
async fn run_receiver(bind_addr: SocketAddr) -> Result<(), Box<dyn Error>> {
    let socket = UdpSocket::bind(bind_addr).await?;
    println!("[RTP RECEIVER] Dang lang nghe UDP tai {bind_addr}...\n");

    let mut buf = [0u8; 2048];
    let mut last_seq: Option<u16> = None;
    let mut received_count: u64 = 0;
    let mut lost_count: u64 = 0;

    loop {
        let (n, peer) = socket.recv_from(&mut buf).await?;
        match RtpHeader::parse_packet(&buf[..n]) {
            Ok((hdr, payload)) => {
                received_count += 1;

                // Kiểm tra bước nhảy Sequence Number để phát hiện gói bị rớt trên đường truyền
                if let Some(prev) = last_seq {
                    let expected = prev.wrapping_add(1);
                    if hdr.sequence_number != expected {
                        let gap = hdr.sequence_number.wrapping_sub(expected) as u64;
                        lost_count += gap;
                        eprintln!(
                            "[LOSS WARN] Bi mat {gap} goi! (mong doi seq={expected}, nhan seq={})",
                            hdr.sequence_number
                        );
                    }
                }
                last_seq = Some(hdr.sequence_number);

                let nal_type = payload.first().map(|b| b & 0x1F).unwrap_or(0);
                let frame_kind = if nal_type == 5 { "IDR-KEY" } else { "P-FRAME" };

                if received_count % 10 == 1 || nal_type == 5 {
                    println!(
                        "[RECV <- {peer}] seq={:04} | ts={:07} | PT={} | M={} | {frame_kind} | {} B | lost={lost_count}",
                        hdr.sequence_number,
                        hdr.timestamp,
                        hdr.payload_type,
                        hdr.marker as u8,
                        payload.len()
                    );
                }
            }
            Err(e) => eprintln!("[RTP ERR] Goi loi tu {peer}: {e}"),
        }
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = env::args().skip(1).collect();
    let mode = args.first().map(String::as_str).unwrap_or("help");

    match mode {
        "receiver" => {
            let addr: SocketAddr = args
                .get(1)
                .map(String::as_str)
                .unwrap_or("127.0.0.1:5004")
                .parse()?;
            run_receiver(addr).await?;
        }
        "sender" => {
            let dest: SocketAddr = args
                .get(1)
                .map(String::as_str)
                .unwrap_or("127.0.0.1:5004")
                .parse()?;
            let frames: u32 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(90);
            run_sender(dest, frames).await?;
        }
        _ => {
            println!("Cach dung:");
            println!("  1) Receiver : cargo run -- receiver [127.0.0.1:5004]");
            println!("  2) Sender   : cargo run -- sender [127.0.0.1:5004] [so_frame]");
        }
    }

    Ok(())
}

// 4. Chạy và kiểm tra trên 2 cửa sổ PowerShell
// Terminal 1 (Khởi động RTP Receiver trên cổng chuẩn 5004):
// cargo run -- receiver
// Terminal 2 (Khởi động RTP Sender phát 90 frame = 3 giây video ở 30 FPS):
// cargo run -- sender 127.0.0.1:5004 90

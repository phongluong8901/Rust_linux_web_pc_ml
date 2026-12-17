// Sang Bước 2 (bước cuối của rtp-video-streamer): hiện thực phân mảnh & ghép mảnh H.264 FU-A (RFC 6184) cho các khung hình lớn vượt quá MTU (1200 byte) — phía Sender tự cắt nhỏ IDR Keyframe (~5.000 byte) thành nhiều gói UDP mang chung timestamp nhưng tăng dần sequence_number, còn Receiver tự tái lắp ráp nguyên vẹn NAL Unit gốc khi nhận đủ từ bit Start (S=1) tới End (E=1).

use bytes::{BufMut, BytesMut};
use std::env;
use std::error::Error;
use std::net::SocketAddr;
use std::time::Duration;
use tokio::net::UdpSocket;

const RTP_VERSION: u8 = 2;
const PT_H264: u8 = 96;
const VIDEO_CLOCK_HZ: u32 = 90_000;
const TARGET_FPS: u32 = 30;
const MAX_RTP_PAYLOAD: usize = 1200; // [M] Ngưỡng an toàn dưới MTU 1500 byte để tránh phân mảnh IP
const NAL_TYPE_FU_A: u8 = 28;        // [M] Mã loại gói phân mảnh FU-A chuẩn RFC 6184

#[derive(Debug, Clone)]
struct RtpHeader {
    version: u8,
    marker: bool,
    payload_type: u8,
    sequence_number: u16,
    timestamp: u32,
    ssrc: u32,
}

impl RtpHeader {
    fn encode_packet(&self, payload: &[u8]) -> Vec<u8> {
        let mut out = BytesMut::with_capacity(12 + payload.len());
        out.put_u8(self.version << 6);
        let m_bit = if self.marker { 0x80 } else { 0x00 };
        out.put_u8(m_bit | (self.payload_type & 0x7F));
        out.put_u16(self.sequence_number);
        out.put_u32(self.timestamp);
        out.put_u32(self.ssrc);
        out.put_slice(payload);
        out.to_vec()
    }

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

// [M] Đóng gói 1 NAL Unit thành 1 gói đơn (nếu <= MTU) hoặc nhiều gói FU-A (nếu > MTU)
fn packetize_h264_nal( // [M]
    nal_unit: &[u8],
    seq: &mut u16,
    timestamp: u32,
    ssrc: u32,
) -> Vec<Vec<u8>> {
    if nal_unit.is_empty() {
        return Vec::new();
    }

    // Trường hợp 1: NAL Unit nhỏ -> gửi nguyên vẹn trong 1 gói Single NAL Unit
    if nal_unit.len() <= MAX_RTP_PAYLOAD {
        let hdr = RtpHeader {
            version: RTP_VERSION,
            marker: true,
            payload_type: PT_H264,
            sequence_number: *seq,
            timestamp,
            ssrc,
        };
        *seq = seq.wrapping_add(1);
        return vec![hdr.encode_packet(nal_unit)];
    }

    // Trường hợp 2: NAL Unit lớn -> phân mảnh FU-A theo RFC 6184
    let orig_nal_header = nal_unit[0];
    let nri_and_f = orig_nal_header & 0xE0; // Giữ nguyên bit F(1) và NRI(2)
    let orig_nal_type = orig_nal_header & 0x1F; // Loại NAL gốc (vd: 5 = IDR Keyframe)
    let fu_indicator = nri_and_f | NAL_TYPE_FU_A; // Byte 0 của FU-A payload

    let body = &nal_unit[1..]; // Bỏ byte header gốc vì đã mã hóa vào fu_indicator + fu_header
    let max_chunk = MAX_RTP_PAYLOAD - 2; // Trừ 2 byte cho [FU Indicator][FU Header]
    let total_chunks = body.chunks(max_chunk).len();
    let mut packets = Vec::with_capacity(total_chunks);

    for (idx, chunk) in body.chunks(max_chunk).enumerate() {
        let is_first = idx == 0;
        let is_last = idx + 1 == total_chunks;

        // FU Header: S(1) | E(1) | R(1)=0 | Type(5)
        let mut fu_header = orig_nal_type;
        if is_first {
            fu_header |= 0x80; // Bật bit Start (S=1)
        }
        if is_last {
            fu_header |= 0x40; // Bật bit End (E=1)
        }

        let mut fu_payload = Vec::with_capacity(2 + chunk.len());
        fu_payload.push(fu_indicator);
        fu_payload.push(fu_header);
        fu_payload.extend_from_slice(chunk);

        let hdr = RtpHeader {
            version: RTP_VERSION,
            marker: is_last, // Chỉ bật Marker=1 ở mảnh cuối cùng của khung hình
            payload_type: PT_H264,
            sequence_number: *seq,
            timestamp, // Mọi mảnh của cùng 1 frame dùng chung Timestamp
            ssrc,
        };
        *seq = seq.wrapping_add(1);
        packets.push(hdr.encode_packet(&fu_payload));
    }

    packets
}

// =========================================================================
// 1. RTP SENDER (Phát cả Keyframe lớn dùng FU-A lẫn P-Frame nhỏ)
// =========================================================================
async fn run_sender(dest: SocketAddr, total_frames: u32) -> Result<(), Box<dyn Error>> {
    let socket = UdpSocket::bind("0.0.0.0:0").await?;
    let ssrc: u32 = 0x2026_CAFE;
    let ticks_per_frame = VIDEO_CLOCK_HZ / TARGET_FPS;
    let mut seq: u16 = 1;
    let mut timestamp: u32 = 0;

    println!("[RTP SENDER] Phat {total_frames} frame ({TARGET_FPS} FPS, FU-A MTU={MAX_RTP_PAYLOAD} B) toi {dest}\n");
    let mut interval = tokio::time::interval(Duration::from_millis(1000 / TARGET_FPS as u64));

    for frame_idx in 1..=total_frames {
        interval.tick().await;

        // [M] Mỗi 30 frame tạo 1 IDR Keyframe lớn (~5000 byte) để kích hoạt phân mảnh FU-A
        let is_keyframe = frame_idx % 30 == 1;
        let nal_unit = if is_keyframe {
            let mut buf = vec![0x65]; // 0x65 = IDR Keyframe (NRI=3, Type=5)
            buf.resize(5000, (frame_idx & 0xFF) as u8);
            buf
        } else {
            let mut buf = vec![0x41]; // 0x41 = P-Frame nhỏ (NRI=2, Type=1)
            buf.extend_from_slice(format!("PFRAME#{frame_idx:04}-DATA").as_bytes());
            buf
        };

        let packets = packetize_h264_nal(&nal_unit, &mut seq, timestamp, ssrc); // [M]
        let frag_count = packets.len();
        for pkt in &packets {
            socket.send_to(pkt, dest).await?;
        }

        if is_keyframe || frame_idx % 15 == 0 || frame_idx == total_frames {
            println!(
                "[SEND] frame={frame_idx:03} | ts={timestamp:07} | {} | {} B -> {frag_count} goi RTP",
                if is_keyframe { "IDR-KEY (FU-A)" } else { "P-FRAME       " },
                nal_unit.len()
            );
        }

        timestamp = timestamp.wrapping_add(ticks_per_frame);
    }

    println!("\n[RTP SENDER] Hoan tat phat {total_frames} frame.");
    Ok(())
}

// =========================================================================
// 2. RTP RECEIVER (Giải mã Single NAL + Tái lắp ráp FU-A nguyên vẹn)
// =========================================================================
async fn run_receiver(bind_addr: SocketAddr) -> Result<(), Box<dyn Error>> {
    let socket = UdpSocket::bind(bind_addr).await?;
    println!("[RTP RECEIVER] Dang lang nghe UDP tai {bind_addr} (Single NAL + FU-A Reassembly)...\n");

    let mut buf = [0u8; 2048];
    let mut last_seq: Option<u16> = None;
    let mut lost_count: u64 = 0;

    // [M] Bộ đệm ghép mảnh FU-A đang lắp ráp dở
    let mut fua_buf: Vec<u8> = Vec::new();
    let mut fua_ts: Option<u32> = None;
    let mut fua_frags: usize = 0;

    loop {
        let (n, peer) = socket.recv_from(&mut buf).await?;
        match RtpHeader::parse_packet(&buf[..n]) {
            Ok((hdr, payload)) => {
                if let Some(prev) = last_seq {
                    let expected = prev.wrapping_add(1);
                    if hdr.sequence_number != expected {
                        let gap = hdr.sequence_number.wrapping_sub(expected) as u64;
                        lost_count += gap;
                        eprintln!("[LOSS WARN] Bi mat {gap} goi (seq={expected}..{})", hdr.sequence_number);
                        fua_buf.clear(); // Hủy frame FU-A đang ghép dở nếu bị mất mảnh
                        fua_ts = None;
                    }
                }
                last_seq = Some(hdr.sequence_number);

                if payload.is_empty() {
                    continue;
                }
                let nal_type = payload[0] & 0x1F;

                // [M] Nhánh xử lý gói phân mảnh FU-A (Type = 28)
                if nal_type == NAL_TYPE_FU_A && payload.len() >= 2 {
                    let fu_indicator = payload[0];
                    let fu_header = payload[1];
                    let is_start = (fu_header & 0x80) != 0;
                    let is_end = (fu_header & 0x40) != 0;
                    let orig_type = fu_header & 0x1F;

                    if is_start {
                        // Khởi tạo bộ đệm mới và khôi phục lại byte NAL Header gốc
                        fua_buf.clear();
                        fua_buf.push((fu_indicator & 0xE0) | orig_type);
                        fua_buf.extend_from_slice(&payload[2..]);
                        fua_ts = Some(hdr.timestamp);
                        fua_frags = 1;
                    } else if fua_ts == Some(hdr.timestamp) {
                        fua_buf.extend_from_slice(&payload[2..]);
                        fua_frags += 1;
                    }

                    if is_end && fua_ts == Some(hdr.timestamp) {
                        println!(
                            "[RECV FU-A OK <- {peer}] ts={:07} | NAL=0x{:02X} (type={orig_type}) | ghep thanh cong {} B tu {fua_frags} manh | lost={lost_count}",
                            hdr.timestamp,
                            fua_buf[0],
                            fua_buf.len()
                        );
                        fua_buf.clear();
                        fua_ts = None;
                    }
                } else {
                    // Nhánh gói đơn (Single NAL Unit)
                    if hdr.sequence_number % 15 == 0 {
                        println!(
                            "[RECV SINGLE  <- {peer}] seq={:04} | ts={:07} | NAL=0x{:02X} | {} B | lost={lost_count}",
                            hdr.sequence_number,
                            hdr.timestamp,
                            payload[0],
                            payload.len()
                        );
                    }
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

// 2. Chạy và kiểm chứng phân mảnh FU-A
// Terminal 1 (Receiver): cargo run -- receiver
// Terminal 2 (Sender): cargo run -- sender 127.0.0.1:5004 90
// (Quan sát các IDR Keyframe 5.000 byte được Sender cắt làm 5 gói RTP và Receiver in [RECV FU-A OK] ... ghep thanh cong 5000 B tu 5 manh.)

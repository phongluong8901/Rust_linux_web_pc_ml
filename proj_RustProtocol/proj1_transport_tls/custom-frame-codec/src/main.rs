// Sang Bước 3 (bước cuối của custom-frame-codec): tích hợp Heartbeat (Ping/Pong) tự động và Idle Timeout bằng tokio::select! + tokio::time::timeout để Server tự ngắt các kết nối treo/chết, đồng thời Client tự gửi Ping định kỳ để giữ kết nối sống.

use bytes::{Buf, BufMut, Bytes, BytesMut};
use futures_util::{SinkExt, StreamExt};
use std::env;
use std::error::Error;
use std::io;
use std::time::Duration; // [M] Biểu diễn khoảng thời gian cho chu kỳ Heartbeat và Idle Timeout
use tokio::net::{TcpListener, TcpStream};
use tokio::time::{interval, timeout}; // [M] interval() tạo bộ đếm định kỳ; timeout() giới hạn thời gian chờ nhận Frame
use tokio_util::codec::{Decoder, Encoder, Framed};

const MAGIC: u16 = 0xCAFE;
const VERSION: u8 = 0x01;
const HEADER_LEN: usize = 12;
const MAX_PAYLOAD_LEN: usize = 1024 * 1024;
const HEARTBEAT_INTERVAL_SECS: u64 = 3; // [M] Client tự động gửi gói Ping mỗi 3 giây
const IDLE_TIMEOUT_SECS: u64 = 8; // [M] Server tự ngắt kết nối nếu quá 8 giây không nhận được bất kỳ Frame nào

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameType {
    Data = 1,
    Ping = 2,
    Pong = 3,
    Ack = 4,
}

impl TryFrom<u8> for FrameType {
    type Error = io::Error;

    fn try_from(v: u8) -> Result<Self, Self::Error> {
        match v {
            1 => Ok(FrameType::Data),
            2 => Ok(FrameType::Ping),
            3 => Ok(FrameType::Pong),
            4 => Ok(FrameType::Ack),
            other => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("FrameType khong hop le: {other}"),
            )),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub frame_type: FrameType,
    pub payload: Bytes,
}

impl Frame {
    pub fn new(frame_type: FrameType, payload: impl Into<Bytes>) -> Self {
        Self {
            frame_type,
            payload: payload.into(),
        }
    }
}

#[derive(Default)]
pub struct FrameCodec;

impl Encoder<Frame> for FrameCodec {
    type Error = io::Error;

    fn encode(&mut self, item: Frame, dst: &mut BytesMut) -> Result<(), Self::Error> {
        let payload_len = item.payload.len();
        if payload_len > MAX_PAYLOAD_LEN {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("Payload qua lon: {payload_len} > {MAX_PAYLOAD_LEN}"),
            ));
        }

        let crc = crc32fast::hash(&item.payload);

        dst.reserve(HEADER_LEN + payload_len);
        dst.put_u16(MAGIC);
        dst.put_u8(VERSION);
        dst.put_u8(item.frame_type as u8);
        dst.put_u32(payload_len as u32);
        dst.put_u32(crc);
        dst.put_slice(&item.payload);

        Ok(())
    }
}

impl Decoder for FrameCodec {
    type Item = Frame;
    type Error = io::Error;

    fn decode(&mut self, src: &mut BytesMut) -> Result<Option<Self::Item>, Self::Error> {
        if src.len() < HEADER_LEN {
            return Ok(None);
        }

        let magic = u16::from_be_bytes([src[0], src[1]]);
        if magic != MAGIC {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("Sai Magic header: 0x{magic:04X} (ky vong 0x{MAGIC:04X})"),
            ));
        }

        let version = src[2];
        if version != VERSION {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("Phien ban khong ho tro: {version}"),
            ));
        }

        let frame_type = FrameType::try_from(src[3])?;
        let payload_len = u32::from_be_bytes([src[4], src[5], src[6], src[7]]) as usize;
        let expected_crc = u32::from_be_bytes([src[8], src[9], src[10], src[11]]);

        if payload_len > MAX_PAYLOAD_LEN {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("Kich thuoc payload vuot gioi han: {payload_len}"),
            ));
        }

        let total_len = HEADER_LEN + payload_len;
        if src.len() < total_len {
            src.reserve(total_len - src.len());
            return Ok(None);
        }

        let mut frame_bytes = src.split_to(total_len);
        frame_bytes.advance(HEADER_LEN);
        let payload = frame_bytes.freeze();

        let actual_crc = crc32fast::hash(&payload);
        if actual_crc != expected_crc {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("Loi CRC32: nhan 0x{actual_crc:08X}, ky vong 0x{expected_crc:08X}"),
            ));
        }

        Ok(Some(Frame {
            frame_type,
            payload,
        }))
    }
}

async fn handle_client(stream: TcpStream) -> Result<(), Box<dyn Error>> {
    let peer = stream.peer_addr()?;
    println!("[SERVER] Client ket noi: {peer} (Idle timeout: {IDLE_TIMEOUT_SECS}s)"); // [M] In kèm ngưỡng Idle Timeout

    let mut framed = Framed::new(stream, FrameCodec);

    loop { // [M] Chuyển sang vòng lặp kết hợp timeout() để phát hiện kết nối im lặng quá lâu
        let next_frame = timeout(Duration::from_secs(IDLE_TIMEOUT_SECS), framed.next()).await; // [M] Chờ Frame tiếp theo tối đa 8 giây

        let frame = match next_frame { // [M] Phân nhánh kết quả chờ
            Err(_) => { // [M] Hết 8 giây không nhận được Ping hay Data nào -> kết nối chết/treo
                println!("[SERVER] Idle timeout ({IDLE_TIMEOUT_SECS}s) -> ngat ket noi: {peer}"); // [M]
                break; // [M] Thoát vòng lặp và đóng socket
            }
            Ok(None) => { // [M] Client chủ động đóng kết nối (EOF)
                println!("[SERVER] Client ngat ket noi: {peer}"); // [M]
                break; // [M]
            }
            Ok(Some(res)) => res?, // [M] Nhận được Frame hợp lệ (hoặc trả lỗi nếu hỏng CRC32/Magic)
        };

        let text = String::from_utf8_lossy(&frame.payload);
        println!("[SERVER <- {peer}] {:?} | {:?}", frame.frame_type, text);

        let reply = match frame.frame_type {
            FrameType::Ping => Frame::new(FrameType::Pong, format!("PONG ({text})")), // [M] Trả về Pong kèm mã chuỗi Ping gốc
            FrameType::Data => Frame::new(FrameType::Ack, format!("ACK: {text}")),
            other => Frame::new(FrameType::Ack, format!("RECEIVED: {other:?}")),
        };

        framed.send(reply).await?;
    }

    Ok(())
}

async fn run_server(addr: &str) -> Result<(), Box<dyn Error>> {
    let listener = TcpListener::bind(addr).await?;
    println!("[SERVER] Dang lang nghe tai {addr}");

    loop {
        let (stream, _) = listener.accept().await?;
        tokio::spawn(async move {
            if let Err(e) = handle_client(stream).await {
                eprintln!("[SERVER ERR] {e}");
            }
        });
    }
}

// [M] Thêm tham số enable_heartbeat để có thể test cả 2 kịch bản: có Heartbeat và không có Heartbeat (bị timeout)
async fn run_client(addr: &str, enable_heartbeat: bool) -> Result<(), Box<dyn Error>> {
    let stream = TcpStream::connect(addr).await?;
    println!(
        "[CLIENT] Da ket noi toi {addr} | Heartbeat: {}", // [M] Hiển thị trạng thái Heartbeat
        if enable_heartbeat { "BAT (moi 3s)" } else { "TAT (se bi server ngat sau 8s)" } // [M]
    );

    let mut framed = Framed::new(stream, FrameCodec);
    let mut ping_timer = interval(Duration::from_secs(HEARTBEAT_INTERVAL_SECS)); // [M] Bộ đếm gửi Ping mỗi 3 giây
    ping_timer.tick().await; // [M] Bỏ qua nhịp tick đầu tiên (xảy ra ngay lập tức lúc khởi tạo)

    let mut data_timer = interval(Duration::from_secs(4)); // [M] Bộ đếm gửi gói Data mẫu mỗi 4 giây
    data_timer.tick().await; // [M] Bỏ qua nhịp tick đầu tiên

    let mut ping_seq = 0_u32; // [M] Đếm số thứ tự gói Ping
    let mut data_seq = 0_u32; // [M] Đếm số thứ tự gói Data (gửi tối đa 2 gói mẫu rồi chỉ còn Heartbeat)

    loop { // [M] Vòng lặp sự kiện bất đồng bộ xử lý đồng thời nhận gói, gửi Ping và gửi Data
        tokio::select! { // [M] Chờ nhánh nào sẵn sàng trước thì thực thi nhánh đó
            incoming = framed.next() => { // [M] Nhánh 1: Nhận Frame phản hồi từ Server
                match incoming {
                    Some(Ok(reply)) => { // [M] Giải mã thành công gói Pong/Ack
                        println!(
                            "[CLIENT <-] {:?} | {:?}",
                            reply.frame_type,
                            String::from_utf8_lossy(&reply.payload)
                        );
                    }
                    Some(Err(e)) => return Err(e.into()), // [M] Lỗi đường truyền hoặc sai CRC32
                    None => { // [M] Server đã đóng kết nối (ví dụ do Idle Timeout)
                        println!("[CLIENT] Server da dong ket noi."); // [M]
                        break; // [M]
                    }
                }
            }
            _ = ping_timer.tick(), if enable_heartbeat => { // [M] Nhánh 2: Đến hạn gửi Heartbeat (chỉ chạy khi bật)
                ping_seq += 1; // [M]
                let msg = format!("ping-{ping_seq}"); // [M]
                println!("[CLIENT ->] Ping | \"{msg}\""); // [M]
                framed.send(Frame::new(FrameType::Ping, msg)).await?; // [M] Gửi Ping giữ kết nối sống
            }
            _ = data_timer.tick(), if data_seq < 2 => { // [M] Nhánh 3: Gửi 2 gói Data mẫu rồi dừng gửi Data
                data_seq += 1; // [M]
                let msg = format!("Du lieu dinh ky #{data_seq}"); // [M]
                println!("[CLIENT ->] Data | \"{msg}\""); // [M]
                framed.send(Frame::new(FrameType::Data, msg)).await?; // [M]
            }
        }
    }

    Ok(())
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = env::args().skip(1).collect(); // [M] Gom toàn bộ tham số dòng lệnh để kiểm tra thêm cờ --no-heartbeat
    let mode = args.first().map(String::as_str).unwrap_or("server"); // [M]

    let addr = args.get(1).map(String::as_str).unwrap_or("127.0.0.1:7001"); // [M]
    let enable_heartbeat = !args.iter().any(|a| a == "--no-heartbeat"); // [M] Tắt Heartbeat nếu truyền --no-heartbeat

    match mode {
        "server" => run_server(addr).await?,
        "client" => run_client(addr, enable_heartbeat).await?, // [M] Truyền cờ bật/tắt Heartbeat
        _ => {
            println!("Cach dung:");
            println!("  Server: cargo run -- server [127.0.0.1:7001]");
            println!("  Client: cargo run -- client [127.0.0.1:7001] [--no-heartbeat]"); // [M]
        }
    }

    Ok(())
}

// 2. Chạy và kiểm tra cả 2 kịch bản
// Terminal 1 (Server):
// cargo run -- server 127.0.0.1:7001
// Terminal 2 (Kịch bản 1 — Bật Heartbeat): Kết nối giữ sống mãi nhờ Ping/Pong mỗi 3 giây (bấm Ctrl+C để dừng):
// cargo run -- client 127.0.0.1:7001
// Terminal 2 (Kịch bản 2 — Tắt Heartbeat): Sau 2 gói Data, Client im lặng -> đúng 8 giây sau Server tự in [SERVER] Idle timeout (8s) -> ngat ket noi và Client tự thoát:
// cargo run -- client 127.0.0.1:7001 --no-heartbeat

// Sang Bước 2 của custom-frame-codec: dựng TCP Server & Client bất đồng bộ (tokio) bọc TcpStream qua Framed::new(stream, FrameCodec) để gửi/nhận trực tiếp các Frame có cấu trúc thay vì đọc/ghi byte thô.

use bytes::{Buf, BufMut, Bytes, BytesMut};
use futures_util::{SinkExt, StreamExt}; // [M] Import SinkExt (gửi .send()) và StreamExt (đọc .next()) cho Framed
use std::env; // [M] Đọc tham số dòng lệnh để chọn chế độ server hoặc client
use std::error::Error; // [M] Kiểu lỗi tổng quát Box<dyn Error> cho các hàm async
use std::io;
use tokio::net::{TcpListener, TcpStream}; // [M] Lắng nghe kết nối TCP (Server) và kết nối tới Server (Client)
use tokio_util::codec::{Decoder, Encoder, Framed}; // [M] Thêm Framed để bọc TcpStream cùng FrameCodec

const MAGIC: u16 = 0xCAFE;
const VERSION: u8 = 0x01;
const HEADER_LEN: usize = 12;
const MAX_PAYLOAD_LEN: usize = 1024 * 1024;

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

// [M] Hàm xử lý riêng cho từng kết nối Client trên 1 task tokio độc lập
async fn handle_client(stream: TcpStream) -> Result<(), Box<dyn Error>> {
    let peer = stream.peer_addr()?; // [M] Lấy địa chỉ IP:Port của Client vừa kết nối
    println!("[SERVER] Client ket noi: {peer}"); // [M] In thông báo có Client mới

    let mut framed = Framed::new(stream, FrameCodec); // [M] Bọc TcpStream bằng FrameCodec để tự động encode/decode từng Frame

    while let Some(res) = framed.next().await { // [M] Chờ và nhận từng Frame hoàn chỉnh cho tới khi Client đóng kết nối
        let frame = res?; // [M] Mở Result; nếu gói lỗi (sai Magic/CRC32) sẽ ngắt kết nối và trả lỗi
        let text = String::from_utf8_lossy(&frame.payload); // [M] Chuyển payload dạng byte sang chuỗi UTF-8 để hiển thị
        println!("[SERVER <- {peer}] {:?} | {:?}", frame.frame_type, text); // [M] In loại Frame và nội dung nhận được

        let reply = match frame.frame_type { // [M] Chọn gói phản hồi tương ứng theo từng loại Frame
            FrameType::Ping => Frame::new(FrameType::Pong, "PONG"), // [M] Nhận Ping -> trả lại Pong
            FrameType::Data => Frame::new(FrameType::Ack, format!("ACK: {text}")), // [M] Nhận Data -> trả lại Ack kèm nội dung
            other => Frame::new(FrameType::Ack, format!("RECEIVED: {other:?}")), // [M] Các loại khác -> xác nhận đã nhận
        };

        framed.send(reply).await?; // [M] Gọi Encoder đóng gói Frame phản hồi và gửi ngay qua TCP
    }

    println!("[SERVER] Client ngat ket noi: {peer}"); // [M] Thông báo khi luồng framed.next() trả về None (EOF)
    Ok(()) // [M] Kết thúc xử lý Client thành công
}

// [M] Khởi chạy TCP Server lắng nghe và chấp nhận nhiều Client đồng thời
async fn run_server(addr: &str) -> Result<(), Box<dyn Error>> {
    let listener = TcpListener::bind(addr).await?; // [M] Mở cổng TCP tại địa chỉ chỉ định (vd: 127.0.0.1:7001)
    println!("[SERVER] Dang lang nghe tai {addr}"); // [M] Thông báo Server sẵn sàng

    loop { // [M] Vòng lặp vô hạn chờ các Client mới kết nối vào
        let (stream, _) = listener.accept().await?; // [M] Chấp nhận 1 kết nối TCP mới
        tokio::spawn(async move { // [M] Đẩy kết nối sang task bất đồng bộ riêng để không chặn các Client khác
            if let Err(e) = handle_client(stream).await { // [M] Gọi hàm xử lý Client và bắt lỗi nếu có
                eprintln!("[SERVER ERR] {e}"); // [M] In lỗi ra stderr mà không làm sập cả Server
            }
        });
    }
}

// [M] Khởi chạy TCP Client gửi liên tiếp nhiều Frame để kiểm chứng giao thức trên mạng thật
async fn run_client(addr: &str) -> Result<(), Box<dyn Error>> {
    let stream = TcpStream::connect(addr).await?; // [M] Mở kết nối TCP tới Server
    println!("[CLIENT] Da ket noi toi {addr}"); // [M] Xác nhận đã kết nối thành công

    let mut framed = Framed::new(stream, FrameCodec); // [M] Bọc kết nối bằng đúng FrameCodec giống phía Server

    let frames_to_send = vec![ // [M] Tạo danh sách các Frame mẫu để gửi lần lượt
        Frame::new(FrameType::Ping, "heartbeat-1"), // [M] Gói Ping kiểm tra sống
        Frame::new(FrameType::Data, "Goi du lieu so 1"), // [M] Gói dữ liệu 1
        Frame::new(FrameType::Data, "Goi du lieu so 2 - gui lien tiep khong dinh goi"), // [M] Gói dữ liệu 2
        Frame::new(FrameType::Data, "Goi du lieu so 3 - kiem tra CRC32"), // [M] Gói dữ liệu 3
    ];

    for f in frames_to_send { // [M] Duyệt và gửi từng Frame tới Server
        println!( // [M] In thông tin gói sắp gửi đi
            "[CLIENT ->] {:?} | {:?}",
            f.frame_type,
            String::from_utf8_lossy(&f.payload)
        );
        framed.send(f).await?; // [M] Đóng gói nhị phân (Header + CRC32 + Payload) và gửi qua TCP

        if let Some(reply) = framed.next().await { // [M] Chờ nhận Frame phản hồi từ Server
            let reply = reply?; // [M] Giải mã Frame phản hồi (tự kiểm tra Magic & CRC32)
            println!( // [M] In phản hồi nhận được từ Server
                "[CLIENT <-] {:?} | {:?}",
                reply.frame_type,
                String::from_utf8_lossy(&reply.payload)
            );
        }
    }

    Ok(()) // [M] Kết thúc phiên Client
}

#[tokio::main] // [M] Macro khởi tạo runtime bất đồng bộ tokio cho hàm main
async fn main() -> Result<(), Box<dyn Error>> { // [M] Chuyển main thành async để gọi .await
    let mode = env::args().nth(1).unwrap_or_else(|| "server".to_string()); // [M] Đọc tham số thứ 1: "server" hoặc "client" (mặc định "server")
    let addr = env::args() // [M] Đọc tham số thứ 2: địa chỉ IP:Port (mặc định "127.0.0.1:7001")
        .nth(2)
        .unwrap_or_else(|| "127.0.0.1:7001".to_string());

    match mode.as_str() { // [M] Điều hướng chạy theo chế độ người dùng chọn
        "server" => run_server(&addr).await?, // [M] Chạy ở chế độ Server
        "client" => run_client(&addr).await?, // [M] Chạy ở chế độ Client
        _ => { // [M] In hướng dẫn nếu nhập sai chế độ
            println!("Cach dung:");
            println!("  Server: cargo run -- server [127.0.0.1:7001]");
            println!("  Client: cargo run -- client [127.0.0.1:7001]");
        }
    }

    Ok(())
}

// 3. Chạy thử trên 2 cửa sổ PowerShell
// Terminal 1 (Server):
// cargo run -- server 127.0.0.1:7001
// Terminal 2 (Client):
// cargo run -- client 127.0.0.1:7001

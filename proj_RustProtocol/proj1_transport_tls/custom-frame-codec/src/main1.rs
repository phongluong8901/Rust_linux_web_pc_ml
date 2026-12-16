use bytes::{Buf, BufMut, Bytes, BytesMut}; // Import các kiểu và trait thao tác bộ đệm byte hiệu năng cao (đọc/ghi/cắt không copy)
use std::io; // Import kiểu lỗi chuẩn io::Error để làm kiểu lỗi cho Encoder/Decoder
use tokio_util::codec::{Decoder, Encoder}; // Import 2 trait chuyển đổi qua lại giữa luồng byte thô và Frame có cấu trúc

const MAGIC: u16 = 0xCAFE; // 2 byte định danh cố định ở đầu mỗi gói tin để phát hiện đúng giao thức
const VERSION: u8 = 0x01; // Số phiên bản giao thức hiện tại (1 byte)
const HEADER_LEN: usize = 12; // Tổng kích thước Header: 2B Magic + 1B Version + 1B Type + 4B Length + 4B CRC32
const MAX_PAYLOAD_LEN: usize = 1024 * 1024; // Giới hạn tối đa 1MB cho mỗi payload để chống tấn công tràn RAM (OOM)

#[repr(u8)] // Ép enum lưu trữ trong bộ nhớ đúng bằng kiểu u8 (1 byte)
#[derive(Debug, Clone, Copy, PartialEq, Eq)] // Tự sinh các trait in debug, sao chép giá trị và so sánh bằng
pub enum FrameType {
    Data = 1, // Gói tin chứa dữ liệu nghiệp vụ thông thường
    Ping = 2, // Gói tin kiểm tra kết nối còn sống (Heartbeat gửi đi)
    Pong = 3, // Gói tin phản hồi lại Ping
    Ack = 4,  // Gói tin xác nhận đã nhận và xử lý thành công
}

impl TryFrom<u8> for FrameType {
    type Error = io::Error; // Kiểu lỗi trả về nếu byte đọc được không khớp với loại nào

    fn try_from(v: u8) -> Result<Self, Self::Error> {
        match v {
            1 => Ok(FrameType::Data), // Byte 1 -> Data
            2 => Ok(FrameType::Ping), // Byte 2 -> Ping
            3 => Ok(FrameType::Pong), // Byte 3 -> Pong
            4 => Ok(FrameType::Ack),  // Byte 4 -> Ack
            other => Err(io::Error::new(
                io::ErrorKind::InvalidData, // Đánh dấu lỗi dữ liệu đầu vào không hợp lệ
                format!("FrameType khong hop le: {other}"), // Thông báo giá trị byte bị sai
            )),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)] // Cho phép in debug, clone (rẻ vì Bytes dùng reference counting) và so sánh
pub struct Frame {
    pub frame_type: FrameType, // Loại gói tin
    pub payload: Bytes,        // Dữ liệu nhị phân bất biến (zero-copy khi tách từ BytesMut)
}

impl Frame {
    // Hàm khởi tạo tiện lợi, nhận mọi kiểu chuyển được sang Bytes (&str, String, Vec<u8>, &[u8]...)
    pub fn new(frame_type: FrameType, payload: impl Into<Bytes>) -> Self {
        Self {
            frame_type,              // Gán loại gói tin
            payload: payload.into(), // Chuyển đổi dữ liệu đầu vào thành Bytes
        }
    }
}

#[derive(Default)] // Cho phép khởi tạo nhanh bằng FrameCodec::default()
pub struct FrameCodec; // Struct rỗng làm bộ mã hóa / giải mã cho tokio-util

impl Encoder<Frame> for FrameCodec {
    type Error = io::Error; // Kiểu lỗi trả về nếu quá trình đóng gói thất bại

    fn encode(&mut self, item: Frame, dst: &mut BytesMut) -> Result<(), Self::Error> {
        let payload_len = item.payload.len(); // Lấy độ dài thực tế của payload (tính bằng byte)
        if payload_len > MAX_PAYLOAD_LEN {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput, // Lỗi dữ liệu gửi đi vượt ngưỡng cho phép
                format!("Payload qua lon: {payload_len} > {MAX_PAYLOAD_LEN}"),
            ));
        }

        let crc = crc32fast::hash(&item.payload); // Tính mã kiểm tra toàn vẹn CRC32 (u32) cho phần payload

        dst.reserve(HEADER_LEN + payload_len); // Cấp phát trước đúng vùng nhớ cần thiết trong buffer đích để tránh realloc
        dst.put_u16(MAGIC); // Ghi 2 byte Magic theo chuẩn mạng Big-Endian
        dst.put_u8(VERSION); // Ghi 1 byte Version
        dst.put_u8(item.frame_type as u8); // Ép FrameType thành 1 byte và ghi vào buffer
        dst.put_u32(payload_len as u32); // Ghi 4 byte độ dài payload (Big-Endian)
        dst.put_u32(crc); // Ghi 4 byte mã CRC32 (Big-Endian)
        dst.put_slice(&item.payload); // Ghi toàn bộ các byte payload vào ngay sau Header

        Ok(()) // Trả về thành công
    }
}

impl Decoder for FrameCodec {
    type Item = Frame; // Kiểu dữ liệu trả về sau khi giải mã xong 1 gói
    type Error = io::Error; // Kiểu lỗi nếu gói tin bị hỏng hoặc sai định dạng

    fn decode(&mut self, src: &mut BytesMut) -> Result<Option<Self::Item>, Self::Error> {
        // Nếu số byte hiện có trong buffer ít hơn 12 byte Header -> chưa đủ để đọc
        if src.len() < HEADER_LEN {
            return Ok(None); // Báo cho tokio biết cần đọc thêm dữ liệu từ TCP socket
        }

        // Đọc thử 2 byte đầu (CHƯA xóa khỏi src) và ghép thành số u16 Big-Endian
        let magic = u16::from_be_bytes([src[0], src[1]]);
        if magic != MAGIC {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("Sai Magic header: 0x{magic:04X} (ky vong 0x{MAGIC:04X})"),
            ));
        }

        let version = src[2]; // Đọc thử byte thứ 3 là Version
        if version != VERSION {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("Phien ban khong ho tro: {version}"),
            ));
        }

        let frame_type = FrameType::try_from(src[3])?; // Chuyển byte thứ 4 thành FrameType, trả lỗi ngay nếu không hợp lệ
        let payload_len = u32::from_be_bytes([src[4], src[5], src[6], src[7]]) as usize; // Đọc 4 byte độ dài payload
        let expected_crc = u32::from_be_bytes([src[8], src[9], src[10], src[11]]); // Đọc 4 byte CRC32 kỳ vọng

        if payload_len > MAX_PAYLOAD_LEN {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("Kich thuoc payload vuot gioi han: {payload_len}"),
            ));
        }

        let total_len = HEADER_LEN + payload_len; // Tổng số byte cần có để hoàn thiện trọn vẹn 1 gói tin

        // Nếu buffer chưa nhận đủ toàn bộ payload (rách gói) -> giữ nguyên src và chờ thêm byte
        if src.len() < total_len {
            src.reserve(total_len - src.len()); // Xin trước phần bộ nhớ còn thiếu để lần đọc sau tối ưu hơn
            return Ok(None); // Trả về None để tokio tiếp tục đọc từ mạng
        }

        let mut frame_bytes = src.split_to(total_len); // Cắt đúng `total_len` byte ra khỏi src (các byte gói sau vẫn nằm lại src -> chống dính gói)
        frame_bytes.advance(HEADER_LEN); // Bỏ qua 12 byte Header đã đọc, con trỏ giờ trỏ thẳng vào đầu payload
        let payload = frame_bytes.freeze(); // Đóng băng BytesMut thành Bytes bất biến (zero-copy)

        let actual_crc = crc32fast::hash(&payload); // Tính lại CRC32 trên payload thực tế vừa nhận được
        if actual_crc != expected_crc {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("Loi CRC32: nhan 0x{actual_crc:08X}, ky vong 0x{expected_crc:08X}"),
            ));
        }

        // Trả về gói tin hợp lệ hoàn chỉnh
        Ok(Some(Frame {
            frame_type,
            payload,
        }))
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut codec = FrameCodec; // Khởi tạo bộ codec để chạy kiểm thử cục bộ

    // === TEST 1: Dính gói (Sticky Packets) - 3 gói nằm liền kề trong cùng 1 buffer ===
    let mut wire_buf = BytesMut::new(); // Buffer giả lập luồng byte truyền trên dây mạng TCP
    codec.encode(
        Frame::new(FrameType::Data, "Xin chao Rust Protocol!"),
        &mut wire_buf,
    )?; // Đóng gói #1 vào wire_buf
    codec.encode(Frame::new(FrameType::Ping, ""), &mut wire_buf)?; // Đóng gói #2 nối đuôi ngay sau gói #1
    codec.encode(Frame::new(FrameType::Ack, "OK_200"), &mut wire_buf)?; // Đóng gói #3 nối đuôi ngay sau gói #2

    println!(
        "[TEST 1] Sticky Packets - Tong byte tren day: {} B",
        wire_buf.len()
    );
    let mut count = 0; // Đếm số gói tách ra thành công
    while let Some(frame) = codec.decode(&mut wire_buf)? {
        // Lặp giải mã liên tục cho tới khi hết gói trong buffer
        count += 1;
        println!(
            "  Goi #{count}: {:?} | Payload: {:?}",
            frame.frame_type,
            String::from_utf8_lossy(&frame.payload) // Chuyển bytes sang chuỗi UTF-8 để in ra màn hình
        );
    }
    assert_eq!(count, 3); // Khẳng định phải tách đúng 3 gói tin độc lập

    // === TEST 2: Rách gói (Fragmented Packets) - Cắt nhỏ gói tin thành từng mảnh 3 byte ===
    let mut full_pkg = BytesMut::new();
    codec.encode(
        Frame::new(FrameType::Data, "Goi tin bi cat nho qua mang TCP"),
        &mut full_pkg,
    )?; // Tạo 1 gói hoàn chỉnh

    let mut recv_buf = BytesMut::new(); // Buffer phía người nhận ban đầu rỗng
    let mut decoded_frag = None; // Biến hứng gói tin sau khi ghép đủ mảnh
    for chunk in full_pkg.chunks(3) {
        // Giả lập mạng TCP chỉ giao lắt nhắt mỗi lần 3 byte
        recv_buf.extend_from_slice(chunk); // Nối 3 byte mới nhận vào cuối buffer người nhận
        if let Some(f) = codec.decode(&mut recv_buf)? {
            // Thử giải mã; khi chưa đủ byte sẽ trả về Ok(None)
            decoded_frag = Some(f); // Đủ byte thì lưu kết quả giải mã được
        }
    }
    let f = decoded_frag.expect("Phai giai ma duoc goi tin sau khi nhan du manh!"); // Đảm bảo đã giải mã thành công
    println!(
        "\n[TEST 2] Fragmented Packet OK -> {:?} | {:?}",
        f.frame_type,
        String::from_utf8_lossy(&f.payload)
    );

    // === TEST 3: Phát hiện lỗi bit bằng CRC32 ===
    let mut corrupted = BytesMut::new();
    codec.encode(
        Frame::new(FrameType::Data, "Du lieu quan trong"),
        &mut corrupted,
    )?; // Tạo gói hợp lệ
    let last_idx = corrupted.len() - 1; // Lấy vị trí byte cuối cùng của payload
    corrupted[last_idx] ^= 0xFF; // Đảo toàn bộ bit của byte cuối để giả lập nhiễu đường truyền

    match codec.decode(&mut corrupted) {
        Err(e) => println!("\n[TEST 3] Phat hien loi CRC32 thanh cong -> {e}"), // Kỳ vọng Decoder phải báo lỗi CRC32
        Ok(_) => panic!("Khong bat duoc loi CRC32!"), // Nếu vẫn giải mã được thì coi như test thất bại
    }

    println!("\n[DONE] Tat ca 3 bai test Codec (Sticky / Fragmented / CRC32) deu PASS!");
    Ok(())
}

// 4. Chạy và kiểm tra
// cargo run

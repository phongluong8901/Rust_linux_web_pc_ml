use std::env; // Đọc tham số dòng lệnh (server / get / put)
use std::error::Error; // Kiểu lỗi tổng quát Box<dyn Error>
use std::net::SocketAddr; // Địa chỉ IP:Port của UDP socket
use std::sync::Arc; // Chia sẻ trạng thái cảm biến/LED an toàn giữa các task
use tokio::net::UdpSocket; // Socket UDP bất đồng bộ
use tokio::sync::RwLock; // Khóa đọc/ghi trạng thái thiết bị mô phỏng

// 4 loại gói tin CoAP (2 bit trong byte 0)
const TYPE_CON: u8 = 0; // Confirmable: yêu cầu bên nhận phải trả lời ACK
const TYPE_NON: u8 = 1; // Non-confirmable: gửi đi không cần ACK (nhẹ, giống fire-and-forget)
const TYPE_ACK: u8 = 2; // Acknowledgement: xác nhận đã nhận gói CON (cùng Message ID)
const TYPE_RST: u8 = 3; // Reset: báo lỗi/từ chối gói tin

// Mã phương thức (Method Code: Class 0) và Mã phản hồi (Response Code: Class 2, 4)
// Công thức RFC 7252: code = (class << 5) | detail
const CODE_GET: u8 = 0x01;              // 0.01 GET
const CODE_PUT: u8 = 0x03;              // 0.03 PUT
const CODE_CHANGED: u8 = (2 << 5) | 4;  // 2.04 Changed (thành công khi PUT)
const CODE_CONTENT: u8 = (2 << 5) | 5;  // 2.05 Content (thành công khi GET)
const CODE_NOT_FOUND: u8 = (4 << 5) | 4;// 4.04 Not Found
const CODE_METHOD_NOT_ALLOWED: u8 = (4 << 5) | 5; // 4.05 Method Not Allowed

const OPT_URI_PATH: u16 = 11; // Số hiệu Option chuẩn của Uri-Path theo RFC 7252

// Cấu trúc 1 gói tin CoAP hoàn chỉnh
#[derive(Debug, Clone)]
struct CoapPacket {
    msg_type: u8,                 // CON (0), NON (1), ACK (2), RST (3)
    code: u8,                     // Method hoặc Response Code
    message_id: u16,              // ID khớp cặp CON <-> ACK (16-bit Big-Endian)
    token: Vec<u8>,               // Token (0..8 byte) khớp Request <-> Response
    options: Vec<(u16, Vec<u8>)>, // Danh sách (Option Number, Value) đã sắp xếp tăng dần
    payload: Vec<u8>,             // Dữ liệu thân gói (đứng sau marker 0xFF)
}

impl CoapPacket {
    // Mã hóa struct CoapPacket thành mảng byte nhị phân chuẩn RFC 7252
    fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(16 + self.payload.len());
        let tkl = (self.token.len() as u8) & 0x0F;

        // Byte 0: [Ver=01 (2 bit)][Type (2 bit)][TKL (4 bit)]
        out.push((1 << 6) | ((self.msg_type & 0x03) << 4) | tkl);
        // Byte 1: Code (Class.Detail)
        out.push(self.code);
        // Byte 2..3: Message ID (Big-Endian)
        out.extend_from_slice(&self.message_id.to_be_bytes());
        // Token (0..8 byte)
        out.extend_from_slice(&self.token);

        // Sắp xếp Options tăng dần theo Option Number để mã hóa dạng Delta
        let mut sorted_opts = self.options.clone();
        sorted_opts.sort_by_key(|(num, _)| *num);

        let mut prev_num = 0_u16;
        for (num, val) in sorted_opts {
            let delta = num - prev_num;
            prev_num = num;
            let len = val.len() as u16;

            // Mã hóa Delta và Length (hỗ trợ giá trị 0..12 trực tiếp trong 4 bit; 13..268 dùng thêm 1 byte)
            let (d_nibble, d_ext) = encode_opt_nibble(delta);
            let (l_nibble, l_ext) = encode_opt_nibble(len);
            out.push((d_nibble << 4) | l_nibble);
            if let Some(b) = d_ext {
                out.push(b);
            }
            if let Some(b) = l_ext {
                out.push(b);
            }
            out.extend_from_slice(&val);
        }

        // Nếu có Payload: bắt buộc chèn Payload Marker 0xFF trước nội dung
        if !self.payload.is_empty() {
            out.push(0xFF);
            out.extend_from_slice(&self.payload);
        }

        out
    }

    // Giải mã mảng byte UDP thành struct CoapPacket
    fn decode(buf: &[u8]) -> Result<Self, String> {
        if buf.len() < 4 {
            return Err("Goi CoAP qua ngan (< 4 byte header)".to_string());
        }

        let ver = buf[0] >> 6;
        if ver != 1 {
            return Err(format!("Phien ban CoAP khong hop le: {ver} (can 1)"));
        }
        let msg_type = (buf[0] >> 4) & 0x03;
        let tkl = (buf[0] & 0x0F) as usize;
        if tkl > 8 || buf.len() < 4 + tkl {
            return Err("Token Length (TKL) khong hop le".to_string());
        }

        let code = buf[1];
        let message_id = u16::from_be_bytes([buf[2], buf[3]]);
        let token = buf[4..4 + tkl].to_vec();

        let mut pos = 4 + tkl;
        let mut options = Vec::new();
        let mut current_opt_num = 0_u16;
        let mut payload = Vec::new();

        // Đọc lần lượt các Option cho tới hết gói hoặc gặp Payload Marker 0xFF
        while pos < buf.len() {
            if buf[pos] == 0xFF {
                pos += 1; // Bỏ qua byte marker 0xFF
                payload = buf[pos..].to_vec();
                break;
            }

            let byte = buf[pos];
            pos += 1;
            let delta = decode_opt_nibble(byte >> 4, buf, &mut pos)?;
            let len = decode_opt_nibble(byte & 0x0F, buf, &mut pos)? as usize;

            if pos + len > buf.len() {
                return Err("Option value bi cat cut".to_string());
            }
            current_opt_num += delta;
            options.push((current_opt_num, buf[pos..pos + len].to_vec()));
            pos += len;
        }

        Ok(Self {
            msg_type,
            code,
            message_id,
            token,
            options,
            payload,
        })
    }

    // Ghép các Option Uri-Path (số 11) thành đường dẫn dạng "temp" hoặc "sensor/temp"
    fn uri_path(&self) -> String {
        self.options
            .iter()
            .filter(|(num, _)| *num == OPT_URI_PATH)
            .map(|(_, val)| String::from_utf8_lossy(val).to_string())
            .collect::<Vec<_>>()
            .join("/")
    }
}

// Hàm phụ mã hóa 4-bit nibble cho Option Delta / Length (hỗ trợ 0..268)
fn encode_opt_nibble(val: u16) -> (u8, Option<u8>) {
    if val < 13 {
        (val as u8, None)
    } else {
        (13, Some((val - 13) as u8))
    }
}

// Hàm phụ giải mã 4-bit nibble cho Option Delta / Length
fn decode_opt_nibble(nibble: u8, buf: &[u8], pos: &mut usize) -> Result<u16, String> {
    match nibble {
        0..=12 => Ok(nibble as u16),
        13 => {
            if *pos >= buf.len() {
                return Err("Thieu byte mo rong Option".to_string());
            }
            let v = buf[*pos] as u16 + 13;
            *pos += 1;
            Ok(v)
        }
        _ => Err(format!("Option nibble {nibble} chua ho tro o Buoc 1")),
    }
}

// Chuyển mã Type/Code sang chuỗi dễ đọc khi in log
fn type_name(t: u8) -> &'static str {
    match t {
        TYPE_CON => "CON",
        TYPE_NON => "NON",
        TYPE_ACK => "ACK",
        TYPE_RST => "RST",
        _ => "?",
    }
}

fn code_name(c: u8) -> String {
    format!("{}.{:02}", c >> 5, c & 0x1F)
}

// Trạng thái thiết bị IoT mô phỏng trên CoAP Server
struct DeviceState {
    led_on: RwLock<bool>,
    temp_c: RwLock<f32>,
}

// Chạy CoAP UDP Server trên cổng 5683 (hoặc cổng tùy chọn)
async fn run_server(addr: SocketAddr) -> Result<(), Box<dyn Error>> {
    let socket = UdpSocket::bind(addr).await?;
    let state = Arc::new(DeviceState {
        led_on: RwLock::new(false),
        temp_c: RwLock::new(27.4),
    });

    println!("[CoAP SERVER] Dang lang nghe UDP tai coap://{addr}");
    println!("  Tai nguyen ho tro: GET /temp | GET /led | PUT /led (payload: ON/OFF)");

    let mut buf = [0u8; 1024];
    loop {
        let (n, peer) = socket.recv_from(&mut buf).await?;
        let req = match CoapPacket::decode(&buf[..n]) {
            Ok(p) => p,
            Err(e) => {
                eprintln!("[CoAP ERR] Goi tin loi tu {peer}: {e}");
                continue;
            }
        };

        let path = req.uri_path();
        println!(
            "[CoAP <- {peer}] type={} code={} mid=0x{:04x} path='/{path}' payload='{}'",
            type_name(req.msg_type),
            code_name(req.code),
            req.message_id,
            String::from_utf8_lossy(&req.payload)
        );

        // Định tuyến tài nguyên theo (Code, Uri-Path)
        let (resp_code, resp_body) = match (req.code, path.as_str()) {
            (CODE_GET, "temp") => {
                let t = *state.temp_c.read().await;
                (CODE_CONTENT, format!("temp={t:.1}C"))
            }
            (CODE_GET, "led") => {
                let on = *state.led_on.read().await;
                (CODE_CONTENT, if on { "LED=ON".to_string() } else { "LED=OFF".to_string() })
            }
            (CODE_PUT, "led") => {
                let cmd = String::from_utf8_lossy(&req.payload).trim().to_uppercase();
                let mut led = state.led_on.write().await;
                *led = cmd == "ON" || cmd == "1";
                (CODE_CHANGED, format!("Da cap nhat LED={}", if *led { "ON" } else { "OFF" }))
            }
            (_, "temp" | "led") => (CODE_METHOD_NOT_ALLOWED, "Method khong duoc ho tro".to_string()),
            _ => (CODE_NOT_FOUND, format!("Khong tim thay tai nguyen '/{path}'")),
        };

        // Quy tắc phản hồi chuẩn RFC 7252:
        // - Nếu Request là CON -> trả về ACK (piggybacked response) cùng Message ID
        // - Nếu Request là NON -> trả về NON với Message ID mới (hoặc cùng ID)
        let resp_type = if req.msg_type == TYPE_CON { TYPE_ACK } else { TYPE_NON };

        let resp = CoapPacket {
            msg_type: resp_type,
            code: resp_code,
            message_id: req.message_id, // Khớp đúng Message ID của Request
            token: req.token,           // Khớp đúng Token của Request
            options: Vec::new(),
            payload: resp_body.into_bytes(),
        };

        let raw_resp = resp.encode();
        socket.send_to(&raw_resp, peer).await?;
    }
}

// Chạy CoAP Client CLI gửi thử gói CON hoặc NON qua UDP
async fn run_client(
    server_addr: SocketAddr,
    method: u8,
    path: &str,
    payload: &str,
    non_confirmable: bool,
) -> Result<(), Box<dyn Error>> {
    let socket = UdpSocket::bind("0.0.0.0:0").await?;
    socket.connect(server_addr).await?;

    // Tách đường dẫn thành các Option Uri-Path (Option #11)
    let options: Vec<(u16, Vec<u8>)> = path
        .trim_start_matches('/')
        .split('/')
        .filter(|s| !s.is_empty())
        .map(|seg| (OPT_URI_PATH, seg.as_bytes().to_vec()))
        .collect();

    let req = CoapPacket {
        msg_type: if non_confirmable { TYPE_NON } else { TYPE_CON },
        code: method,
        message_id: 0x1234,
        token: vec![0xAB, 0xCD], // Token 2 byte để khớp với Response
        options,
        payload: payload.as_bytes().to_vec(),
    };

    let encoded = req.encode();
    println!(
        "[CoAP CLIENT ->] Gui {} {} /{} ({} byte UDP)...",
        type_name(req.msg_type),
        code_name(req.code),
        path.trim_start_matches('/'),
        encoded.len()
    );
    socket.send(&encoded).await?;

    // Chờ nhận phản hồi từ Server (timeout 2 giây)
    let mut buf = [0u8; 1024];
    let n = tokio::time::timeout(std::time::Duration::from_secs(2), socket.recv(&mut buf)).await??;
    let resp = CoapPacket::decode(&buf[..n])?;

    println!(
        "[CoAP CLIENT <-] type={} code={} mid=0x{:04x} token={:02x?} | Payload: {}",
        type_name(resp.msg_type),
        code_name(resp.code),
        resp.message_id,
        resp.token,
        String::from_utf8_lossy(&resp.payload)
    );
    Ok(())
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = env::args().skip(1).collect();
    let mode = args.first().map(String::as_str).unwrap_or("server");
    let addr: SocketAddr = "127.0.0.1:15683".parse()?; // Dùng cổng 15683 (chuẩn 5683 + 10000)

    match mode {
        "server" => {
            let bind_addr: SocketAddr = args
                .get(1)
                .map(String::as_str)
                .unwrap_or("127.0.0.1:15683")
                .parse()?;
            run_server(bind_addr).await?;
        }
        "get" => {
            let path = args.get(1).map(String::as_str).unwrap_or("temp");
            let is_non = args.iter().any(|a| a == "--non");
            run_client(addr, CODE_GET, path, "", is_non).await?;
        }
        "put" => {
            let path = args.get(1).map(String::as_str).unwrap_or("led");
            let val = args.get(2).map(String::as_str).unwrap_or("ON");
            let is_non = args.iter().any(|a| a == "--non");
            run_client(addr, CODE_PUT, path, val, is_non).await?;
        }
        _ => {
            println!("Cach dung:");
            println!("  1) Server         : cargo run -- server [127.0.0.1:15683]");
            println!("  2) GET (CON/NON)  : cargo run -- get temp [--non]");
            println!("  3) PUT (CON/NON)  : cargo run -- put led ON [--non]");
        }
    }

    Ok(())
}

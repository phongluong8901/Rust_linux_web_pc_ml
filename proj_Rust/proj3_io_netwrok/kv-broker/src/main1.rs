// Bước 1: RESP Parser Zero-Copy & Kho lưu trữ DashMap (src/main.rs)Giao thức RESP của Redis dùng ký tự đầu tiên để định danh kiểu dữ liệu, kết thúc mỗi phần bằng \r\n:+OK\r\n $\rightarrow$ Simple String-ERR ...\r\n $\rightarrow$ Error:1\r\n $\rightarrow$ Integer$5\r\nhello\r\n $\rightarrow$ Bulk String (độ dài 5 byte); $-1\r\n là Null*2\r\n$3\r\nGET\r\n$3\r\nkey\r\n $\rightarrow$ Array gồm 2 phần tử (mọi lệnh Client gửi lên đều là Array of Bulk Strings).

use bytes::{Buf, Bytes, BytesMut}; // Buf: cung cấp hàm .advance(); Bytes: slice bất biến clone O(1); BytesMut: buffer động gom gói TCP
use dashmap::DashMap;              // Bảng băm đa luồng chia mảnh (sharded RwLock), tối ưu cho C10K không nghẽn khóa
use std::sync::Arc;                // Con trỏ đếm tham chiếu an toàn đa luồng để chia sẻ DashMap giữa các Tokio task
use tokio::io::{AsyncReadExt, AsyncWriteExt}; // Các hàm đọc/ghi socket bất đồng bộ (.read_buf, .write_all)
use tokio::net::{TcpListener, TcpStream};     // TcpListener mở cổng lắng nghe; TcpStream đại diện cho 1 kết nối TCP

const LISTEN_ADDR: &str = "127.0.0.1:16379";  // Địa chỉ IP và cổng lắng nghe (dùng 16379 để tránh đụng cổng 6379 của Redis)

type Db = Arc<DashMap<String, Bytes>>;        // Kiểu bí danh cho kho dữ liệu chia sẻ toàn cục (Key = String, Value = Bytes)

// =========================================================================
// KHỐI 1: CẤU TRÚC DỮ LIỆU RESP & BỘ PARSE THỦ CÔNG
// =========================================================================
#[derive(Debug)]                              // Cho phép in cấu trúc ra log để debug nếu cần
enum RespValue {                              // Đại diện cho 6 kiểu dữ liệu cơ bản của giao thức RESP
    SimpleString(String),                     // Chuỗi đơn bắt đầu bằng '+', vd: +OK\r\n
    Error(String),                            // Thông báo lỗi bắt đầu bằng '-', vd: -ERR ...\r\n
    Integer(i64),                             // Số nguyên 64-bit bắt đầu bằng ':', vd: :1\r\n
    BulkString(Bytes),                        // Chuỗi nhị phân có độ dài bắt đầu bằng '$', vd: $5\r\nhello\r\n
    Null,                                     // Giá trị rỗng (không tồn tại key), chuẩn RESP là $-1\r\n
    Array(Vec<RespValue>),                    // Mảng các phần tử RESP bắt đầu bằng '*', vd: *2\r\n...
}

impl RespValue {
    // Chuyển đổi một RespValue thành mảng byte (Vec<u8>) chuẩn RESP để gửi qua TCP
    fn encode(&self) -> Vec<u8> {
        match self {
            RespValue::SimpleString(s) => format!("+{}\r\n", s).into_bytes(), // Ghép '+' + chuỗi + \r\n
            RespValue::Error(e) => format!("-{}\r\n", e).into_bytes(),        // Ghép '-' + nội dung lỗi + \r\n
            RespValue::Integer(n) => format!(":{}\r\n", n).into_bytes(),      // Ghép ':' + số nguyên + \r\n
            RespValue::Null => b"$-1\r\n".to_vec(),                           // Trả về chuỗi byte cố định cho Null
            RespValue::BulkString(b) => {
                let mut out = format!("${}\r\n", b.len()).into_bytes();       // Ghi phần đầu "$<độ_dài>\r\n"
                out.extend_from_slice(b);                                     // Nối dữ liệu nhị phân gốc vào sau
                out.extend_from_slice(b"\r\n");                               // Kết thúc bằng \r\n
                out
            }
            RespValue::Array(items) => {
                let mut out = format!("*{}\r\n", items.len()).into_bytes();   // Ghi phần đầu "*<số_phần_tử>\r\n"
                for item in items {                                           // Duyệt từng phần tử con trong mảng
                    out.extend_from_slice(&item.encode());                    // Đệ quy mã hóa phần tử con và nối vào `out`
                }
                out
            }
        }
    }
}

// Tìm vị trí đầu tiên xuất hiện cặp ký tự kết thúc dòng "\r\n" trong mảng byte
fn find_crlf(buf: &[u8]) -> Option<usize> {
    buf.windows(2).position(|w| w == b"\r\n") // Trượt cửa sổ 2 byte, trả về index ngay khi khớp "\r\n"
}

// Parse đệ quy 1 gói RESP từ lát cắt `src`
// Trả về: Ok(Some((giá_trị, số_byte_đã_đọc))) | Ok(None) nếu thiếu byte | Err nếu sai cú pháp
fn parse_resp(src: &[u8]) -> Result<Option<(RespValue, usize)>, String> {
    if src.is_empty() {                       // Nếu chưa có byte nào trong buffer
        return Ok(None);                      // Báo cần đọc thêm dữ liệu từ socket
    }

    match src[0] {                            // Kiểm tra byte đầu tiên để xác định kiểu dữ liệu RESP
        b'+' => {                             // Trường hợp Simple String: +<text>\r\n
            let Some(end) = find_crlf(&src[1..]) else { return Ok(None); }; // Tìm \r\n tính từ sau dấu '+'
            let s = String::from_utf8_lossy(&src[1..1 + end]).to_string();  // Cắt phần nội dung chữ ở giữa
            Ok(Some((RespValue::SimpleString(s), 1 + end + 2)))             // Tổng byte đã đọc = 1 ('+') + end + 2 (\r\n)
        }
        b':' => {                             // Trường hợp Integer: :<num>\r\n
            let Some(end) = find_crlf(&src[1..]) else { return Ok(None); }; // Chưa thấy \r\n -> đợi đọc thêm
            let s = std::str::from_utf8(&src[1..1 + end]).map_err(|_| "Integer khong hop le")?; // Ép sang &str
            let n: i64 = s.parse().map_err(|_| "Khong parse duoc so nguyen")?;                  // Đổi chữ sang số i64
            Ok(Some((RespValue::Integer(n), 1 + end + 2)))                  // Trả về Integer + số byte đã tiêu thụ
        }
        b'$' => {                             // Trường hợp Bulk String: $<len>\r\n<data>\r\n
            let Some(end) = find_crlf(&src[1..]) else { return Ok(None); }; // Tìm \r\n kết thúc dòng độ dài
            let len_str = std::str::from_utf8(&src[1..1 + end]).map_err(|_| "Do dai Bulk loi")?;
            let len: isize = len_str.parse().map_err(|_| "Do dai Bulk khong phai so")?; // Parse độ dài (có thể là -1)

            let header_len = 1 + end + 2;     // Độ dài phần header: '$' + <len> + "\r\n"
            if len == -1 {                    // Theo chuẩn RESP, độ dài -1 đại diện cho Null
                return Ok(Some((RespValue::Null, header_len)));
            }
            if len < 0 {                      // Mọi độ dài âm khác -1 đều là lỗi giao thức
                return Err("Do dai Bulk am khong hop le".to_string());
            }

            let total_len = header_len + (len as usize) + 2; // Tổng độ dài trọn gói = header + data + "\r\n" cuối
            if src.len() < total_len {        // Nếu TCP mới đẩy tới một nửa payload
                return Ok(None);              // Trả về None để vòng lặp ngoài gọi read_buf() đọc tiếp
            }
            let data = Bytes::copy_from_slice(&src[header_len..header_len + (len as usize)]); // Cắt phần data thành Bytes
            Ok(Some((RespValue::BulkString(data), total_len))) // Trả về BulkString + tổng byte đã đọc
        }
        b'*' => {                             // Trường hợp Array: *<count>\r\n<elem1><elem2>...
            let Some(end) = find_crlf(&src[1..]) else { return Ok(None); }; // Tìm \r\n kết thúc dòng số lượng
            let cnt_str = std::str::from_utf8(&src[1..1 + end]).map_err(|_| "So luong Array loi")?;
            let count: usize = cnt_str.parse().map_err(|_| "So luong Array khong hop le")?; // Số phần tử trong mảng

            let mut pos = 1 + end + 2;        // Con trỏ vị trí bắt đầu của phần tử đầu tiên
            let mut items = Vec::with_capacity(count); // Cấp phát sẵn mảng chứa đủ `count` phần tử

            for _ in 0..count {               // Lặp đúng `count` lần để parse từng phần tử con
                match parse_resp(&src[pos..])? { // Gọi đệ quy parse phần còn lại từ vị trí `pos`
                    Some((val, consumed)) => {
                        items.push(val);      // Lưu phần tử vừa parse được
                        pos += consumed;      // Dịch con trỏ `pos` qua phần tử vừa đọc
                    }
                    None => return Ok(None),  // Mảng chưa nhận đủ phần tử -> đợi TCP gửi thêm
                }
            }
            Ok(Some((RespValue::Array(items), pos))) // Trả về Array hoàn chỉnh + tổng byte `pos`
        }
        other => Err(format!("Ky tu dau RESP khong hop le: 0x{:02X}", other)), // Byte đầu không thuộc chuẩn RESP
    }
}

// =========================================================================
// KHỐI 2: BỘ THỰC THI LỆNH REDIS (PING | ECHO | SET | GET | DEL)
// =========================================================================
fn execute_command(frame: RespValue, db: &Db) -> RespValue {
    let RespValue::Array(args) = frame else { // Mọi lệnh Client gửi lên bắt buộc phải là RESP Array
        return RespValue::Error("ERR lenh phai la RESP Array".to_string());
    };
    if args.is_empty() {                      // Chặn mảng rỗng (*0\r\n)
        return RespValue::Error("ERR lenh rong".to_string());
    }

    let mut parts: Vec<Bytes> = Vec::with_capacity(args.len()); // Chuyển toàn bộ đối số trong Array sang Vec<Bytes>
    for arg in args {
        match arg {
            RespValue::BulkString(b) => parts.push(b),          // Giữ nguyên Bytes của BulkString
            RespValue::SimpleString(s) => parts.push(Bytes::from(s)), // Chuyển SimpleString sang Bytes
            _ => return RespValue::Error("ERR doi so phai la chuoi".to_string()), // Từ chối kiểu khác
        }
    }

    let cmd = String::from_utf8_lossy(&parts[0]).to_ascii_uppercase(); // Lấy tên lệnh (phần tử 0) và viết HOA

    match cmd.as_str() {                      // Định tuyến theo tên lệnh
        "PING" => {
            if parts.len() > 1 {              // Nếu có kèm thông điệp (vd: PING hello)
                RespValue::BulkString(parts[1].clone()) // Trả lại đúng thông điệp đó
            } else {
                RespValue::SimpleString("PONG".to_string()) // Mặc định trả về +PONG\r\n
            }
        }
        "ECHO" => {
            if parts.len() != 2 {             // Kiểm tra đúng 1 tham số
                return RespValue::Error("ERR cu phap: ECHO <message>".to_string());
            }
            RespValue::BulkString(parts[1].clone()) // Trả nguyên văn tham số
        }
        "SET" => {
            if parts.len() != 3 {             // Kiểm tra đúng 2 tham số: key và value
                return RespValue::Error("ERR cu phap: SET <key> <value>".to_string());
            }
            let key = String::from_utf8_lossy(&parts[1]).to_string(); // Đổi key sang String
            db.insert(key, parts[2].clone()); // Ghi vào DashMap (chỉ khóa đúng 1 shard, clone Bytes là O(1))
            RespValue::SimpleString("OK".to_string()) // Trả về +OK\r\n
        }
        "GET" => {
            if parts.len() != 2 {             // Kiểm tra đúng 1 tham số: key
                return RespValue::Error("ERR cu phap: GET <key>".to_string());
            }
            let key = String::from_utf8_lossy(&parts[1]); // Tham chiếu key không cần cấp phát String mới nếu hợp lệ UTF-8
            match db.get(key.as_ref()) {      // Tra cứu trong DashMap
                Some(val) => RespValue::BulkString(val.value().clone()), // Tìm thấy -> clone Bytes (O(1)) trả về
                None => RespValue::Null,      // Không có key -> trả về $-1\r\n
            }
        }
        "DEL" => {
            if parts.len() < 2 {              // Hỗ trợ xóa 1 hoặc nhiều key cùng lúc
                return RespValue::Error("ERR cu phap: DEL <key> [key2 ...]".to_string());
            }
            let mut deleted = 0i64;           // Biến đếm số key thực sự tồn tại và đã bị xóa
            for p in &parts[1..] {            // Duyệt từng key được truyền vào
                let key = String::from_utf8_lossy(p);
                if db.remove(key.as_ref()).is_some() { // Nếu xóa thành công
                    deleted += 1;             // Tăng biến đếm
                }
            }
            RespValue::Integer(deleted)       // Trả về số lượng key đã xóa (:N\r\n)
        }
        _ => RespValue::Error(format!("ERR lenh khong ho tro: '{}'", cmd)), // Lệnh lạ -> trả lỗi RESP
    }
}

// =========================================================================
// KHỐI 3: XỬ LÝ TỪNG KẾT NỐI TCP (HỖ TRỢ PIPELINING)
// =========================================================================
async fn handle_client(mut stream: TcpStream, peer: std::net::SocketAddr, db: Db) {
    let mut buf = BytesMut::with_capacity(4096); // Cấp phát bộ đệm 4 KB cho kết nối này

    loop {                                    // Vòng lặp chính duy trì kết nối sống với Client
        loop {                                // Vòng lặp trong: xử lý hết các lệnh đã có sẵn trong `buf` (Pipelining)
            match parse_resp(&buf) {
                Ok(Some((frame, consumed))) => {
                    buf.advance(consumed);    // Xóa gọn `consumed` byte vừa parse khỏi đầu `buf` (zero-copy)
                    let resp = execute_command(frame, &db); // Thực thi lệnh trên DashMap
                    if stream.write_all(&resp.encode()).await.is_err() { // Gửi kết quả RESP về Client
                        return;               // Lỗi ghi -> thoát task, tự động đóng socket
                    }
                }
                Ok(None) => break,            // Chưa đủ byte cho lệnh kế tiếp -> thoát vòng lặp trong để đọc socket
                Err(e) => {
                    let err_resp = RespValue::Error(format!("ERR {}", e)); // Gửi thông báo lỗi cú pháp
                    let _ = stream.write_all(&err_resp.encode()).await;
                    return;                   // Ngắt kết nối khi Client gửi sai giao thức
                }
            }
        }

        match stream.read_buf(&mut buf).await { // Ngủ chờ dữ liệu mới từ mạng đổ vào cuối `buf`
            Ok(0) => return,                  // Client chủ động đóng kết nối (EOF) -> kết thúc task
            Ok(_) => {}                       // Có dữ liệu mới -> quay lên đầu vòng lặp để parse tiếp
            Err(e) => {
                eprintln!("[{}] Loi IO: {}", peer, e); // In lỗi mạng rồi thoát
                return;
            }
        }
    }
}

// =========================================================================
// KHỐI 4: MAIN — KHỞI CHẠY SERVER C10K
// =========================================================================
#[tokio::main]                                // Khởi tạo bộ chạy đa luồng bất đồng bộ Tokio
async fn main() -> tokio::io::Result<()> {
    let listener = TcpListener::bind(LISTEN_ADDR).await?; // Mở cổng TCP 16379
    let db: Db = Arc::new(DashMap::new());    // Khởi tạo kho Key-Value DashMap rỗng bọc trong Arc

    println!("[kv-broker] Mini Redis (RESP) dang lang nghe tai {}", LISTEN_ADDR);
    println!("[kv-broker] Lenh ho tro: PING | ECHO | SET | GET | DEL\n");

    loop {                                    // Vòng lặp vô tận đón kết nối mới
        let (stream, peer) = listener.accept().await?; // Chờ 1 Client kết nối vào
        let db_clone = Arc::clone(&db);       // Nhân bản con trỏ Arc (tăng ref-count, không copy dữ liệu)
        tokio::spawn(async move {             // Đẩy Client vào 1 Tokio task độc lập chạy song song
            handle_client(stream, peer, db_clone).await;
        });
    }
}

// Chạy thử Bước 1:
// Cửa sổ 1: Chạy server:

// PowerShell


// cargo run
// Cửa sổ 2: Nếu máy có redis-cli thì chạy thẳng redis-cli -p 16379. Nếu không có, test ngay bằng PowerShell gửi raw RESP:

// PowerShell


// $tcp = New-Object System.Net.Sockets.TcpClient("127.0.0.1", 16379)
// $s = $tcp.GetStream()
// $w = New-Object System.IO.StreamWriter($s); $w.AutoFlush = $true
// $r = New-Object System.IO.StreamReader($s)

// # Gửi 3 lệnh liên tiếp theo chuẩn RESP (Pipelining): PING, SET node1 online, GET node1
// $payload = "*1`r`n`$4`r`nPING`r`n" +
//            "*3`r`n`$3`r`nSET`r`n`$5`r`nnode1`r`n`$6`r`nonline`r`n" +
//            "*2`r`n`$3`r`nGET`r`n`$5`r`nnode1`r`n"
// $w.Write($payload)

// # Đọc kết quả trả về (+PONG, +OK, $6 / online)
// 1..4 | ForEach-Object { $r.ReadLine() }
// $tcp.Close()
// Thấy in ra +PONG, +OK, $6, online là bộ RESP parser + DashMap đã chạy chuẩn. Chạy thử xong báo mình sang Bước 2 (TTL / EXPIRE / Background Janitor) nhé!
use bytes::{BufMut, BytesMut}; // Đóng gói các trường i16/i32 Big-Endian theo chuẩn pgwire v3
use std::env; // Đọc tham số dòng lệnh (server / client)
use std::error::Error; // Kiểu lỗi tổng quát Box<dyn Error>
use std::net::SocketAddr; // Địa chỉ TCP lắng nghe (mặc định 127.0.0.1:5432)
use tokio::io::{AsyncReadExt, AsyncWriteExt}; // Đọc/ghi byte trực tiếp trên TcpStream
use tokio::net::{TcpListener, TcpStream}; // Socket TCP bất đồng bộ

const SSL_REQUEST_CODE: i32 = 80877103; // Mã đặc biệt (0x04D2162F) khi psql hỏi bật SSL
const PG_PROTOCOL_V3: i32 = 196608;     // Phiên bản 3.0 = (3 << 16) | 0
const OID_TEXT: i32 = 25;               // Mã kiểu dữ liệu TEXT trong PostgreSQL

// =========================================================================
// CÁC HÀM ĐÓNG GÓI BACKEND MESSAGE (SERVER -> CLIENT) CHUẨN PGWIRE V3
// Định dạng chung: [Tag: 1 byte][Length: i32 BE (gồm chính 4 byte len)][Payload]
// =========================================================================

fn write_msg(out: &mut BytesMut, tag: u8, payload: &[u8]) {
    out.put_u8(tag);
    out.put_i32((4 + payload.len()) as i32);
    out.put_slice(payload);
}

// 'R' (AuthenticationOk): báo xác thực thành công (trust mode, không hỏi mật khẩu)
fn encode_auth_ok(out: &mut BytesMut) {
    write_msg(out, b'R', &0_i32.to_be_bytes());
}

// 'S' (ParameterStatus): gửi thông tin cấu hình server cho psql hiển thị
fn encode_param_status(out: &mut BytesMut, key: &str, val: &str) {
    let mut payload = BytesMut::new();
    payload.put_slice(key.as_bytes());
    payload.put_u8(0);
    payload.put_slice(val.as_bytes());
    payload.put_u8(0);
    write_msg(out, b'S', &payload);
}

// 'Z' (ReadyForQuery): báo server rảnh ('I' = Idle), sẵn sàng nhận câu SQL tiếp theo
fn encode_ready_for_query(out: &mut BytesMut) {
    write_msg(out, b'Z', &[b'I']);
}

// 'T' (RowDescription): mô tả tên và kiểu dữ liệu của các cột trả về
fn encode_row_description(out: &mut BytesMut, cols: &[&str]) {
    let mut payload = BytesMut::new();
    payload.put_i16(cols.len() as i16);
    for col in cols {
        payload.put_slice(col.as_bytes());
        payload.put_u8(0);        // Tên cột kết thúc bằng byte NULL
        payload.put_i32(0);       // Table OID (0 = không gắn bảng cụ thể)
        payload.put_i16(0);       // Column attribute number
        payload.put_i32(OID_TEXT); // Type OID = 25 (TEXT)
        payload.put_i16(-1);      // Type size (-1 = độ dài biến thiên)
        payload.put_i32(-1);      // Type modifier
        payload.put_i16(0);       // Format code (0 = text)
    }
    write_msg(out, b'T', &payload);
}

// 'D' (DataRow): đóng gói 1 dòng dữ liệu (mỗi ô gồm [len: i32 BE][bytes])
fn encode_data_row(out: &mut BytesMut, values: &[&str]) {
    let mut payload = BytesMut::new();
    payload.put_i16(values.len() as i16);
    for val in values {
        payload.put_i32(val.len() as i32);
        payload.put_slice(val.as_bytes());
    }
    write_msg(out, b'D', &payload);
}

// 'C' (CommandComplete): báo hoàn tất lệnh kèm tag (vd: "SELECT 3")
fn encode_command_complete(out: &mut BytesMut, tag: &str) {
    let mut payload = BytesMut::new();
    payload.put_slice(tag.as_bytes());
    payload.put_u8(0);
    write_msg(out, b'C', &payload);
}

// 'E' (ErrorResponse): trả thông báo lỗi chuẩn cho Client khi cú pháp chưa hỗ trợ
fn encode_error_response(out: &mut BytesMut, msg: &str) {
    let mut payload = BytesMut::new();
    payload.put_u8(b'S'); // Severity
    payload.put_slice(b"ERROR\0");
    payload.put_u8(b'C'); // SQLSTATE code (42601 = syntax_error)
    payload.put_slice(b"42601\0");
    payload.put_u8(b'M'); // Message
    payload.put_slice(msg.as_bytes());
    payload.put_u8(0);
    payload.put_u8(0); // Byte 0x00 kết thúc danh sách trường lỗi
    write_msg(out, b'E', &payload);
}

// =========================================================================
// 1. POSTGRESQL MOCK SERVER
// =========================================================================
async fn handle_pg_client(mut stream: TcpStream) -> Result<(), Box<dyn Error + Send + Sync>> {
    let peer = stream.peer_addr()?;
    println!("[PGWIRE SERVER] Ket noi moi tu {peer}");

    // --- GIAI ĐOẠN 1: ĐỌC STARTUP MESSAGE (và xử lý SSLRequest nếu psql gửi) ---
    let mut user = String::from("postgres");
    loop {
        let len = stream.read_i32().await?;
        if len < 8 || len > 10_000 {
            return Err(format!("Do dai StartupMessage khong hop le: {len}").into());
        }
        let code = stream.read_i32().await?;

        if code == SSL_REQUEST_CODE {
            // Từ chối SSL ('N') -> psql sẽ lập tức gửi tiếp StartupMessage ở kết nối không mã hóa
            stream.write_all(b"N").await?;
            stream.flush().await?;
            continue;
        }

        if code != PG_PROTOCOL_V3 {
            return Err(format!("Chi ho tro PostgreSQL Protocol v3 (nhan {code})").into());
        }

        // Đọc các cặp tham số key\0value\0 (user, database, application_name...)
        let body_len = (len - 8) as usize;
        let mut body = vec![0u8; body_len];
        stream.read_exact(&mut body).await?;
        let parts: Vec<&str> = body
            .split(|&b| b == 0)
            .filter(|s| !s.is_empty())
            .filter_map(|s| std::str::from_utf8(s).ok())
            .collect();
        for pair in parts.chunks(2) {
            if pair.len() == 2 && pair[0] == "user" {
                user = pair[1].to_string();
            }
        }
        println!("[PGWIRE STARTUP] user='{user}' | params={parts:?}");
        break;
    }

    // Gửi chuỗi bắt tay hoàn tất: AuthenticationOk -> ParameterStatus -> ReadyForQuery
    let mut handshake = BytesMut::new();
    encode_auth_ok(&mut handshake);
    encode_param_status(&mut handshake, "server_version", "16.0 (Rust pgwire-mock-db)");
    encode_param_status(&mut handshake, "client_encoding", "UTF8");
    encode_ready_for_query(&mut handshake);
    stream.write_all(&handshake).await?;
    stream.flush().await?;

    // --- GIAI ĐOẠN 2: VÒNG LẶP NHẬN TRUY VẤN TỪ CLIENT ---
    loop {
        let tag = match stream.read_u8().await {
            Ok(b) => b,
            Err(_) => break, // Client đóng kết nối
        };
        let len = stream.read_i32().await?;
        let payload_len = (len - 4).max(0) as usize;
        let mut payload = vec![0u8; payload_len];
        if payload_len > 0 {
            stream.read_exact(&mut payload).await?;
        }

        match tag {
            // 'Q' = Simple Query
            b'Q' => {
                let sql = String::from_utf8_lossy(&payload)
                    .trim_end_matches('\0')
                    .trim()
                    .to_string();
                println!("[QUERY <- {user}] {sql}");

                let mut resp = BytesMut::new();
                let upper = sql.trim_end_matches(';').trim().to_ascii_uppercase();

                if upper == "SELECT 1" {
                    encode_row_description(&mut resp, &["?column?"]);
                    encode_data_row(&mut resp, &["1"]);
                    encode_command_complete(&mut resp, "SELECT 1");
                } else if upper == "SELECT VERSION()" {
                    encode_row_description(&mut resp, &["version"]);
                    encode_data_row(&mut resp, &["PostgreSQL 16.0 on Rust pgwire-mock-db"]);
                    encode_command_complete(&mut resp, "SELECT 1");
                } else if upper.starts_with("SELECT * FROM DEVICES") {
                    encode_row_description(&mut resp, &["id", "name", "ip", "status"]);
                    encode_data_row(&mut resp, &["1", "orangepi-zero3", "192.168.1.50", "online"]);
                    encode_data_row(&mut resp, &["2", "esp32-s3-cam", "192.168.1.61", "online"]);
                    encode_data_row(&mut resp, &["3", "stm32h7-node", "192.168.1.72", "idle"]);
                    encode_command_complete(&mut resp, "SELECT 3");
                } else if upper.is_empty() {
                    write_msg(&mut resp, b'I', &[]); // EmptyQueryResponse
                } else {
                    encode_error_response(
                        &mut resp,
                        &format!("Lenh chua duoc ho tro o Buoc 1: '{sql}'. Thu: SELECT * FROM devices;"),
                    );
                }

                // Kết thúc mọi lượt phản hồi bằng ReadyForQuery ('Z')
                encode_ready_for_query(&mut resp);
                stream.write_all(&resp).await?;
                stream.flush().await?;
            }
            // 'X' = Terminate
            b'X' => {
                println!("[PGWIRE CLOSED] Client '{user}' ({peer}) gui Terminate.");
                break;
            }
            other => {
                eprintln!("[PGWIRE WARN] Bo qua message tag '{}' (0x{other:02X})", other as char);
            }
        }
    }

    Ok(())
}

async fn run_server(addr: SocketAddr) -> Result<(), Box<dyn Error>> {
    let listener = TcpListener::bind(addr).await?;
    println!("[PGWIRE-MOCK-DB] Dang lang nghe PostgreSQL v3 tai {addr}");
    println!("  Ket noi bang psql : psql -h {} -p {} -U postgres\n", addr.ip(), addr.port());

    loop {
        let (stream, _) = listener.accept().await?;
        tokio::spawn(async move {
            if let Err(e) = handle_pg_client(stream).await {
                eprintln!("[PGWIRE ERR] {e}");
            }
        });
    }
}

// =========================================================================
// 2. CLI TEST TÍCH HỢP (Nói chuyện trực tiếp bằng PostgreSQL Wire Protocol v3)
// =========================================================================
async fn run_test_client(addr: SocketAddr, sql: &str) -> Result<(), Box<dyn Error>> {
    let mut stream = TcpStream::connect(addr).await?;

    // 1. Gửi StartupMessage v3 với user=postgres, database=lab
    let mut startup_body = BytesMut::new();
    startup_body.put_i32(PG_PROTOCOL_V3);
    startup_body.put_slice(b"user\0postgres\0database\0lab\0\0");

    let mut startup = BytesMut::new();
    startup.put_i32((4 + startup_body.len()) as i32);
    startup.put_slice(&startup_body);
    stream.write_all(&startup).await?;

    // Đọc đến khi nhận ReadyForQuery ('Z')
    loop {
        let tag = stream.read_u8().await?;
        let len = stream.read_i32().await?;
        let mut body = vec![0u8; (len - 4) as usize];
        stream.read_exact(&mut body).await?;
        if tag == b'Z' {
            break;
        }
    }

    // 2. Gửi Simple Query ('Q')
    let mut query_msg = BytesMut::new();
    let mut q_payload = sql.as_bytes().to_vec();
    q_payload.push(0);
    write_msg(&mut query_msg, b'Q', &q_payload);
    stream.write_all(&query_msg).await?;

    println!("[PG CLIENT -> {addr}] SQL: {sql}\n");

    // 3. Đọc và in bảng kết quả (RowDescription, DataRow, CommandComplete, ErrorResponse)
    loop {
        let tag = stream.read_u8().await?;
        let len = stream.read_i32().await?;
        let mut body = vec![0u8; (len - 4) as usize];
        stream.read_exact(&mut body).await?;

        match tag {
            b'T' => {
                let ncols = i16::from_be_bytes([body[0], body[1]]) as usize;
                let mut pos = 2;
                let mut names = Vec::with_capacity(ncols);
                for _ in 0..ncols {
                    let nul = body[pos..].iter().position(|&b| b == 0).unwrap_or(0);
                    names.push(String::from_utf8_lossy(&body[pos..pos + nul]).to_string());
                    pos += nul + 1 + 18; // Bỏ qua 18 byte metadata của cột
                }
                println!("  | {} |", names.join(" | "));
                println!("  {}", "-".repeat(48));
            }
            b'D' => {
                let ncols = i16::from_be_bytes([body[0], body[1]]) as usize;
                let mut pos = 2;
                let mut vals = Vec::with_capacity(ncols);
                for _ in 0..ncols {
                    let vlen = i32::from_be_bytes([
                        body[pos],
                        body[pos + 1],
                        body[pos + 2],
                        body[pos + 3],
                    ]) as usize;
                    pos += 4;
                    vals.push(String::from_utf8_lossy(&body[pos..pos + vlen]).to_string());
                    pos += vlen;
                }
                println!("  | {} |", vals.join(" | "));
            }
            b'C' => {
                let done = String::from_utf8_lossy(&body).trim_end_matches('\0').to_string();
                println!("\n  [DONE] {done}");
            }
            b'E' => {
                let err = String::from_utf8_lossy(&body).replace('\0', " ");
                eprintln!("  [PG ERROR] {err}");
            }
            b'Z' => break,
            _ => {}
        }
    }

    // Gửi Terminate ('X') đóng phiên lịch sự
    let mut term = BytesMut::new();
    write_msg(&mut term, b'X', &[]);
    stream.write_all(&term).await?;
    Ok(())
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = env::args().skip(1).collect();
    let mode = args.first().map(String::as_str).unwrap_or("server");

    match mode {
        "server" => {
            let addr: SocketAddr = args
                .get(1)
                .map(String::as_str)
                .unwrap_or("127.0.0.1:5432")
                .parse()?;
            run_server(addr).await?;
        }
        "client" => {
            let sql = args
                .get(1)
                .map(String::as_str)
                .unwrap_or("SELECT * FROM devices;");
            let addr: SocketAddr = args
                .get(2)
                .map(String::as_str)
                .unwrap_or("127.0.0.1:5432")
                .parse()?;
            run_test_client(addr, sql).await?;
        }
        _ => {
            println!("Cach dung:");
            println!("  1) PG Server   : cargo run -- server [127.0.0.1:5432]");
            println!("  2) Test Client : cargo run -- client \"SELECT * FROM devices;\" [127.0.0.1:5432]");
        }
    }
    Ok(())
}

// 4. Chạy và kiểm tra trên 2 cửa sổ PowerShell
// Terminal 1 (Chạy PostgreSQL Mock Server trên cổng 5432 — nếu máy đang chạy Postgres thật thì đổi sang 15432):
// cargo run -- server 127.0.0.1:15432
// Terminal 2 (Test bằng CLI tích hợp hoặc bằng psql chính chủ):
// # Cách 1: Dùng Client tích hợp
// cargo run -- client "SELECT * FROM devices;" 127.0.0.1:15432
// cargo run -- client "SELECT version();" 127.0.0.1:15432

// # Cách 2: Nếu máy đã cài psql
// # psql -h 127.0.0.1 -p 15432 -U postgres

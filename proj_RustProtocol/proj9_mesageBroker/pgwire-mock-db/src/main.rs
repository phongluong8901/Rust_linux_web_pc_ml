// Sang Bước 2 (bước cuối của pgwire-mock-db): nâng cấp bảng devices sang trạng thái lưu trữ động trên RAM (Arc<RwLock<Vec<Device>>>) chia sẻ giữa mọi kết nối, hỗ trợ đầy đủ SELECT, INSERT INTO devices VALUES (...) và DELETE FROM devices WHERE id = ..., kèm trả về CommandComplete (INSERT 0 1, DELETE 1) và ErrorResponse ('E') chuẩn PostgreSQL v3.

use bytes::{BufMut, BytesMut};
use std::env;
use std::error::Error;
use std::net::SocketAddr;
use std::sync::Arc; // [M] Chia sẻ cơ sở dữ liệu trên RAM giữa nhiều kết nối Client đồng thời
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::RwLock; // [M] Khóa đọc/ghi bất đồng bộ cho bảng devices

const SSL_REQUEST_CODE: i32 = 80877103;
const PG_PROTOCOL_V3: i32 = 196608;
const OID_TEXT: i32 = 25;

// [M] Cấu trúc 1 bản ghi trong bảng `devices` lưu trên RAM
#[derive(Clone, Debug)]
struct Device { // [M]
    id: u32,        // [M]
    name: String,   // [M]
    ip: String,     // [M]
    status: String, // [M]
} // [M]

type DbState = Arc<RwLock<Vec<Device>>>; // [M]

// [M] Khởi tạo dữ liệu mẫu ban đầu cho bảng `devices`
fn init_db() -> DbState { // [M]
    Arc::new(RwLock::new(vec![
        Device {
            id: 1,
            name: "orangepi-zero3".to_string(),
            ip: "192.168.1.50".to_string(),
            status: "online".to_string(),
        },
        Device {
            id: 2,
            name: "esp32-s3-cam".to_string(),
            ip: "192.168.1.61".to_string(),
            status: "online".to_string(),
        },
        Device {
            id: 3,
            name: "stm32h7-node".to_string(),
            ip: "192.168.1.72".to_string(),
            status: "idle".to_string(),
        },
    ]))
}

// =========================================================================
// CÁC HÀM ĐÓNG GÓI BACKEND MESSAGE (SERVER -> CLIENT) CHUẨN PGWIRE V3
// =========================================================================

fn write_msg(out: &mut BytesMut, tag: u8, payload: &[u8]) {
    out.put_u8(tag);
    out.put_i32((4 + payload.len()) as i32);
    out.put_slice(payload);
}

fn encode_auth_ok(out: &mut BytesMut) {
    write_msg(out, b'R', &0_i32.to_be_bytes());
}

fn encode_param_status(out: &mut BytesMut, key: &str, val: &str) {
    let mut payload = BytesMut::new();
    payload.put_slice(key.as_bytes());
    payload.put_u8(0);
    payload.put_slice(val.as_bytes());
    payload.put_u8(0);
    write_msg(out, b'S', &payload);
}

fn encode_ready_for_query(out: &mut BytesMut) {
    write_msg(out, b'Z', &[b'I']);
}

fn encode_row_description(out: &mut BytesMut, cols: &[&str]) {
    let mut payload = BytesMut::new();
    payload.put_i16(cols.len() as i16);
    for col in cols {
        payload.put_slice(col.as_bytes());
        payload.put_u8(0);
        payload.put_i32(0);
        payload.put_i16(0);
        payload.put_i32(OID_TEXT);
        payload.put_i16(-1);
        payload.put_i32(-1);
        payload.put_i16(0);
    }
    write_msg(out, b'T', &payload);
}

fn encode_data_row(out: &mut BytesMut, values: &[&str]) {
    let mut payload = BytesMut::new();
    payload.put_i16(values.len() as i16);
    for val in values {
        payload.put_i32(val.len() as i32);
        payload.put_slice(val.as_bytes());
    }
    write_msg(out, b'D', &payload);
}

fn encode_command_complete(out: &mut BytesMut, tag: &str) {
    let mut payload = BytesMut::new();
    payload.put_slice(tag.as_bytes());
    payload.put_u8(0);
    write_msg(out, b'C', &payload);
}

fn encode_error_response(out: &mut BytesMut, msg: &str) {
    let mut payload = BytesMut::new();
    payload.put_u8(b'S');
    payload.put_slice(b"ERROR\0");
    payload.put_u8(b'C');
    payload.put_slice(b"42601\0");
    payload.put_u8(b'M');
    payload.put_slice(msg.as_bytes());
    payload.put_u8(0);
    payload.put_u8(0);
    write_msg(out, b'E', &payload);
}

// [M] Parse nhanh câu lệnh: INSERT INTO devices VALUES (4, 'luckfox-pico', '192.168.1.88', 'online')
fn parse_insert_device(sql: &str) -> Result<Device, String> { // [M]
    let open = sql.find('(').ok_or("Thieu dau '(' trong VALUES")?;
    let close = sql.rfind(')').ok_or("Thieu dau ')' trong VALUES")?;
    if close <= open {
        return Err("Cu phap VALUES(...) khong hop le".to_string());
    }
    let inner = &sql[open + 1..close];
    let parts: Vec<String> = inner
        .split(',')
        .map(|s| s.trim().trim_matches('\'').trim_matches('"').to_string())
        .collect();
    if parts.len() != 4 {
        return Err("Can dung 4 gia tri: (id, 'name', 'ip', 'status')".to_string());
    }
    let id: u32 = parts[0]
        .parse()
        .map_err(|_| format!("ID khong phai so nguyen duong: '{}'", parts[0]))?;
    Ok(Device {
        id,
        name: parts[1].clone(),
        ip: parts[2].clone(),
        status: parts[3].clone(),
    })
}

// [M] Parse nhanh câu lệnh: DELETE FROM devices WHERE id = 2
fn parse_delete_id(sql: &str) -> Result<u32, String> { // [M]
    let (_, rhs) = sql
        .split_once('=')
        .ok_or("Thieu dieu kien 'WHERE id = <so>'")?;
    rhs.trim()
        .trim_end_matches(';')
        .trim()
        .parse::<u32>()
        .map_err(|_| format!("ID xoa khong hop le: '{}'", rhs.trim()))
}

// =========================================================================
// 1. POSTGRESQL MOCK SERVER (Hỗ trợ SELECT / INSERT / DELETE trên RAM)
// =========================================================================
async fn handle_pg_client(
    mut stream: TcpStream,
    db: DbState, // [M] Nhận tham chiếu tới bảng devices dùng chung
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let peer = stream.peer_addr()?;
    println!("[PGWIRE SERVER] Ket noi moi tu {peer}");

    let mut user = String::from("postgres");
    loop {
        let len = stream.read_i32().await?;
        if len < 8 || len > 10_000 {
            return Err(format!("Do dai StartupMessage khong hop le: {len}").into());
        }
        let code = stream.read_i32().await?;

        if code == SSL_REQUEST_CODE {
            stream.write_all(b"N").await?;
            stream.flush().await?;
            continue;
        }

        if code != PG_PROTOCOL_V3 {
            return Err(format!("Chi ho tro PostgreSQL Protocol v3 (nhan {code})").into());
        }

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

    let mut handshake = BytesMut::new();
    encode_auth_ok(&mut handshake);
    encode_param_status(&mut handshake, "server_version", "16.0 (Rust pgwire-mock-db)");
    encode_param_status(&mut handshake, "client_encoding", "UTF8");
    encode_ready_for_query(&mut handshake);
    stream.write_all(&handshake).await?;
    stream.flush().await?;

    loop {
        let tag = match stream.read_u8().await {
            Ok(b) => b,
            Err(_) => break,
        };
        let len = stream.read_i32().await?;
        let payload_len = (len - 4).max(0) as usize;
        let mut payload = vec![0u8; payload_len];
        if payload_len > 0 {
            stream.read_exact(&mut payload).await?;
        }

        match tag {
            b'Q' => {
                let sql = String::from_utf8_lossy(&payload)
                    .trim_end_matches('\0')
                    .trim()
                    .to_string();
                println!("[QUERY <- {user}] {sql}");

                let mut resp = BytesMut::new();
                let clean = sql.trim_end_matches(';').trim();
                let upper = clean.to_ascii_uppercase();

                if upper == "SELECT 1" {
                    encode_row_description(&mut resp, &["?column?"]);
                    encode_data_row(&mut resp, &["1"]);
                    encode_command_complete(&mut resp, "SELECT 1");
                } else if upper == "SELECT VERSION()" {
                    encode_row_description(&mut resp, &["version"]);
                    encode_data_row(&mut resp, &["PostgreSQL 16.0 on Rust pgwire-mock-db"]);
                    encode_command_complete(&mut resp, "SELECT 1");
                } else if upper.starts_with("SELECT * FROM DEVICES") {
                    // [M] Đọc trực tiếp từ bảng devices trên RAM
                    let rows = db.read().await;
                    encode_row_description(&mut resp, &["id", "name", "ip", "status"]);
                    for dev in rows.iter() {
                        let id_s = dev.id.to_string();
                        encode_data_row(&mut resp, &[&id_s, &dev.name, &dev.ip, &dev.status]);
                    }
                    encode_command_complete(&mut resp, &format!("SELECT {}", rows.len()));
                } else if upper.starts_with("INSERT INTO DEVICES") {
                    // [M] Thêm bản ghi mới vào RAM (kiểm tra trùng ID)
                    match parse_insert_device(clean) {
                        Ok(dev) => {
                            let mut rows = db.write().await;
                            if rows.iter().any(|d| d.id == dev.id) {
                                encode_error_response(
                                    &mut resp,
                                    &format!("Trung khoa chinh: device id={} da ton tai!", dev.id),
                                );
                            } else {
                                rows.push(dev);
                                encode_command_complete(&mut resp, "INSERT 0 1");
                            }
                        }
                        Err(e) => encode_error_response(&mut resp, &e),
                    }
                } else if upper.starts_with("DELETE FROM DEVICES") {
                    // [M] Xóa bản ghi theo id trong RAM
                    match parse_delete_id(clean) {
                        Ok(del_id) => {
                            let mut rows = db.write().await;
                            let before = rows.len();
                            rows.retain(|d| d.id != del_id);
                            let deleted = before - rows.len();
                            encode_command_complete(&mut resp, &format!("DELETE {deleted}"));
                        }
                        Err(e) => encode_error_response(&mut resp, &e),
                    }
                } else if upper.is_empty() {
                    write_msg(&mut resp, b'I', &[]);
                } else {
                    encode_error_response(
                        &mut resp,
                        &format!("Lenh chua ho tro: '{sql}'. Thu SELECT / INSERT / DELETE tren bang devices."),
                    );
                }

                encode_ready_for_query(&mut resp);
                stream.write_all(&resp).await?;
                stream.flush().await?;
            }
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
    let db = init_db(); // [M] Khởi tạo bảng devices dùng chung
    println!("[PGWIRE-MOCK-DB] Dang lang nghe PostgreSQL v3 tai {addr} (SELECT / INSERT / DELETE)");
    println!("  Ket noi bang psql : psql -h {} -p {} -U postgres\n", addr.ip(), addr.port());

    loop {
        let (stream, _) = listener.accept().await?;
        let db_ref = Arc::clone(&db); // [M]
        tokio::spawn(async move {
            if let Err(e) = handle_pg_client(stream, db_ref).await {
                eprintln!("[PGWIRE ERR] {e}");
            }
        });
    }
}

// =========================================================================
// 2. CLI TEST TÍCH HỢP
// =========================================================================
async fn run_test_client(addr: SocketAddr, sql: &str) -> Result<(), Box<dyn Error>> {
    let mut stream = TcpStream::connect(addr).await?;

    let mut startup_body = BytesMut::new();
    startup_body.put_i32(PG_PROTOCOL_V3);
    startup_body.put_slice(b"user\0postgres\0database\0lab\0\0");

    let mut startup = BytesMut::new();
    startup.put_i32((4 + startup_body.len()) as i32);
    startup.put_slice(&startup_body);
    stream.write_all(&startup).await?;

    loop {
        let tag = stream.read_u8().await?;
        let len = stream.read_i32().await?;
        let mut body = vec![0u8; (len - 4) as usize];
        stream.read_exact(&mut body).await?;
        if tag == b'Z' {
            break;
        }
    }

    let mut query_msg = BytesMut::new();
    let mut q_payload = sql.as_bytes().to_vec();
    q_payload.push(0);
    write_msg(&mut query_msg, b'Q', &q_payload);
    stream.write_all(&query_msg).await?;

    println!("[PG CLIENT -> {addr}] SQL: {sql}\n");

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
                    pos += nul + 1 + 18;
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
            println!("  2) Test Client : cargo run -- client \"<SQL>\" [127.0.0.1:5432]");
        }
    }
    Ok(())
}


// 2. Chạy và kiểm chứng INSERT / SELECT / DELETE
// Terminal 1 (Chạy Server trên cổng 15432):
// cargo run -- server 127.0.0.1:15432
// Terminal 2 (Thử thêm, xóa và kiểm tra lại bảng):
// # 1. Thêm thiết bị mới
// cargo run -- client "INSERT INTO devices VALUES (4, 'luckfox-pico', '192.168.1.88', 'online');" 127.0.0.1:15432

// # 2. Kiểm tra danh sách sau khi thêm
// cargo run -- client "SELECT * FROM devices;" 127.0.0.1:15432

// # 3. Xóa thiết bị id=2 và kiểm tra lại
// cargo run -- client "DELETE FROM devices WHERE id = 2;" 127.0.0.1:15432
// cargo run -- client "SELECT * FROM devices;" 127.0.0.1:15432

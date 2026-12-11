// Sang Bước 2: Cơ chế TTL (SET ... EX, EXPIRE, TTL) & Luồng dọn rác nền (Active + Lazy Expiration).

// Giống Redis thật, ta kết hợp 2 cơ chế song song để quản lý thời gian sống của key:

// Lazy Expiration (Kiểm tra khi đọc): Khi Client gọi GET / TTL / EXPIRE, nếu key đã quá hạn expires_at thì xóa ngay và coi như không tồn tại (chú ý phải thả khóa đọc của DashMap trước khi gọi .remove() để tránh deadlock trên cùng 1 shard).

// Active Expiration (Luồng dọn rác nền): Một Tokio task chạy định kỳ mỗi 1 giây quét và xóa các key hết hạn nhưng không ai đọc lại, tránh rò rỉ RAM.

use bytes::{Buf, Bytes, BytesMut};
use dashmap::DashMap;
use std::sync::Arc;
use std::time::{Duration, Instant}; // [MỚI] Lưu mốc hết hạn (Instant) và khoảng thời gian TTL (Duration)
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

const LISTEN_ADDR: &str = "127.0.0.1:16379";

// [MỚI] Mỗi mục lưu trữ giờ gồm dữ liệu + mốc thời gian hết hạn (None = sống vĩnh viễn)
struct Entry {
    value: Bytes,
    expires_at: Option<Instant>,
}

impl Entry {
    // [MỚI] Kiểm tra xem key đã quá hạn chưa
    fn is_expired(&self) -> bool {
        self.expires_at.map_or(false, |t| Instant::now() >= t)
    }
}

// [MỚI] Đổi Value của DashMap từ `Bytes` sang `Entry`
type Db = Arc<DashMap<String, Entry>>;

// =========================================================================
// KHỐI 1: RESP PARSER & ENCODER (GIỮ NGUYÊN TỪ BƯỚC 1)
// =========================================================================
#[derive(Debug)]
enum RespValue {
    SimpleString(String),
    Error(String),
    Integer(i64),
    BulkString(Bytes),
    Null,
    Array(Vec<RespValue>),
}

impl RespValue {
    fn encode(&self) -> Vec<u8> {
        match self {
            RespValue::SimpleString(s) => format!("+{}\r\n", s).into_bytes(),
            RespValue::Error(e) => format!("-{}\r\n", e).into_bytes(),
            RespValue::Integer(n) => format!(":{}\r\n", n).into_bytes(),
            RespValue::Null => b"$-1\r\n".to_vec(),
            RespValue::BulkString(b) => {
                let mut out = format!("${}\r\n", b.len()).into_bytes();
                out.extend_from_slice(b);
                out.extend_from_slice(b"\r\n");
                out
            }
            RespValue::Array(items) => {
                let mut out = format!("*{}\r\n", items.len()).into_bytes();
                for item in items {
                    out.extend_from_slice(&item.encode());
                }
                out
            }
        }
    }
}

fn find_crlf(buf: &[u8]) -> Option<usize> {
    buf.windows(2).position(|w| w == b"\r\n")
}

fn parse_resp(src: &[u8]) -> Result<Option<(RespValue, usize)>, String> {
    if src.is_empty() {
        return Ok(None);
    }

    match src[0] {
        b'+' => {
            let Some(end) = find_crlf(&src[1..]) else { return Ok(None); };
            let s = String::from_utf8_lossy(&src[1..1 + end]).to_string();
            Ok(Some((RespValue::SimpleString(s), 1 + end + 2)))
        }
        b':' => {
            let Some(end) = find_crlf(&src[1..]) else { return Ok(None); };
            let s = std::str::from_utf8(&src[1..1 + end]).map_err(|_| "Integer khong hop le")?;
            let n: i64 = s.parse().map_err(|_| "Khong parse duoc so nguyen")?;
            Ok(Some((RespValue::Integer(n), 1 + end + 2)))
        }
        b'$' => {
            let Some(end) = find_crlf(&src[1..]) else { return Ok(None); };
            let len_str = std::str::from_utf8(&src[1..1 + end]).map_err(|_| "Do dai Bulk loi")?;
            let len: isize = len_str.parse().map_err(|_| "Do dai Bulk khong phai so")?;

            let header_len = 1 + end + 2;
            if len == -1 {
                return Ok(Some((RespValue::Null, header_len)));
            }
            if len < 0 {
                return Err("Do dai Bulk am khong hop le".to_string());
            }

            let total_len = header_len + (len as usize) + 2;
            if src.len() < total_len {
                return Ok(None);
            }
            let data = Bytes::copy_from_slice(&src[header_len..header_len + (len as usize)]);
            Ok(Some((RespValue::BulkString(data), total_len)))
        }
        b'*' => {
            let Some(end) = find_crlf(&src[1..]) else { return Ok(None); };
            let cnt_str = std::str::from_utf8(&src[1..1 + end]).map_err(|_| "So luong Array loi")?;
            let count: usize = cnt_str.parse().map_err(|_| "So luong Array khong hop le")?;

            let mut pos = 1 + end + 2;
            let mut items = Vec::with_capacity(count);

            for _ in 0..count {
                match parse_resp(&src[pos..])? {
                    Some((val, consumed)) => {
                        items.push(val);
                        pos += consumed;
                    }
                    None => return Ok(None),
                }
            }
            Ok(Some((RespValue::Array(items), pos)))
        }
        other => Err(format!("Ky tu dau RESP khong hop le: 0x{:02X}", other)),
    }
}

// =========================================================================
// KHỐI 2 [CẬP NHẬT]: THỰC THI LỆNH (THÊM `SET ... EX`, `EXPIRE`, `TTL`)
// =========================================================================
fn execute_command(frame: RespValue, db: &Db) -> RespValue {
    let RespValue::Array(args) = frame else {
        return RespValue::Error("ERR lenh phai la RESP Array".to_string());
    };
    if args.is_empty() {
        return RespValue::Error("ERR lenh rong".to_string());
    }

    let mut parts: Vec<Bytes> = Vec::with_capacity(args.len());
    for arg in args {
        match arg {
            RespValue::BulkString(b) => parts.push(b),
            RespValue::SimpleString(s) => parts.push(Bytes::from(s)),
            _ => return RespValue::Error("ERR doi so phai la chuoi".to_string()),
        }
    }

    let cmd = String::from_utf8_lossy(&parts[0]).to_ascii_uppercase();

    match cmd.as_str() {
        "PING" => {
            if parts.len() > 1 {
                RespValue::BulkString(parts[1].clone())
            } else {
                RespValue::SimpleString("PONG".to_string())
            }
        }
        "ECHO" => {
            if parts.len() != 2 {
                return RespValue::Error("ERR cu phap: ECHO <message>".to_string());
            }
            RespValue::BulkString(parts[1].clone())
        }
        "SET" => {
            // [MỚI] Hỗ trợ cả `SET <k> <v>` (3 phần) và `SET <k> <v> EX <giây>` (5 phần)
            if parts.len() != 3 && parts.len() != 5 {
                return RespValue::Error("ERR cu phap: SET <key> <value> [EX <seconds>]".to_string());
            }
            let expires_at = if parts.len() == 5 {
                let opt = String::from_utf8_lossy(&parts[3]).to_ascii_uppercase();
                if opt != "EX" {
                    return RespValue::Error("ERR tuy chon SET chi ho tro EX".to_string());
                }
                let secs_str = String::from_utf8_lossy(&parts[4]);
                let Ok(secs) = secs_str.parse::<u64>() else {
                    return RespValue::Error("ERR so giay EX khong hop le".to_string());
                };
                Some(Instant::now() + Duration::from_secs(secs)) // Tính mốc hết hạn
            } else {
                None
            };

            let key = String::from_utf8_lossy(&parts[1]).to_string();
            db.insert(
                key,
                Entry {
                    value: parts[2].clone(),
                    expires_at,
                },
            );
            RespValue::SimpleString("OK".to_string())
        }
        "GET" => {
            if parts.len() != 2 {
                return RespValue::Error("ERR cu phap: GET <key>".to_string());
            }
            let key = String::from_utf8_lossy(&parts[1]);

            // [MỚI] Lazy Expiration: đọc trong block riêng để thả khóa DashMap trước khi gọi remove()
            let expired = {
                match db.get(key.as_ref()) {
                    Some(entry) if !entry.is_expired() => {
                        return RespValue::BulkString(entry.value.clone());
                    }
                    Some(_) => true,  // Key có tồn tại nhưng đã hết hạn -> đánh dấu để xóa
                    None => return RespValue::Null,
                }
            };
            if expired {
                db.remove(key.as_ref()); // Xóa an toàn sau khi đã thả khóa đọc (tránh deadlock)
            }
            RespValue::Null
        }
        "EXPIRE" => {
            // [MỚI] Đặt thời gian sống (giây) cho key đã tồn tại: trả về :1 nếu thành công, :0 nếu không có key
            if parts.len() != 3 {
                return RespValue::Error("ERR cu phap: EXPIRE <key> <seconds>".to_string());
            }
            let key = String::from_utf8_lossy(&parts[1]);
            let secs_str = String::from_utf8_lossy(&parts[2]);
            let Ok(secs) = secs_str.parse::<u64>() else {
                return RespValue::Error("ERR so giay EXPIRE khong hop le".to_string());
            };

            let expired = {
                match db.get_mut(key.as_ref()) {
                    Some(mut entry) if !entry.is_expired() => {
                        entry.expires_at = Some(Instant::now() + Duration::from_secs(secs));
                        return RespValue::Integer(1); // Đặt hạn thành công
                    }
                    Some(_) => true,                  // Key đã hết hạn từ trước
                    None => return RespValue::Integer(0),
                }
            };
            if expired {
                db.remove(key.as_ref());
            }
            RespValue::Integer(0)
        }
        "TTL" => {
            // [MỚI] Xem số giây còn lại: >=0 (số giây), -1 (không có hạn), -2 (không tồn tại / đã hết hạn)
            if parts.len() != 2 {
                return RespValue::Error("ERR cu phap: TTL <key>".to_string());
            }
            let key = String::from_utf8_lossy(&parts[1]);

            let expired = {
                match db.get(key.as_ref()) {
                    Some(entry) if entry.is_expired() => true,
                    Some(entry) => match entry.expires_at {
                        None => return RespValue::Integer(-1), // Sống vĩnh viễn
                        Some(t) => {
                            let rem = t.saturating_duration_since(Instant::now()).as_secs() as i64;
                            return RespValue::Integer(rem);
                        }
                    },
                    None => return RespValue::Integer(-2),     // Không tồn tại
                }
            };
            if expired {
                db.remove(key.as_ref());
            }
            RespValue::Integer(-2)
        }
        "DEL" => {
            if parts.len() < 2 {
                return RespValue::Error("ERR cu phap: DEL <key> [key2 ...]".to_string());
            }
            let mut deleted = 0i64;
            for p in &parts[1..] {
                let key = String::from_utf8_lossy(p);
                if db.remove(key.as_ref()).is_some() {
                    deleted += 1;
                }
            }
            RespValue::Integer(deleted)
        }
        _ => RespValue::Error(format!("ERR lenh khong ho tro: '{}'", cmd)),
    }
}

// =========================================================================
// KHỐI 3 [MỚI]: LUỒNG DỌN RÁC NỀN (ACTIVE EXPIRATION JANITOR)
// =========================================================================
async fn run_ttl_janitor(db: Db) {
    let mut ticker = tokio::time::interval(Duration::from_secs(1)); // Đánh thức mỗi 1 giây
    loop {
        ticker.tick().await;
        // Giữ lại các key chưa hết hạn, tự động xóa mọi key đã quá hạn trên từng shard của DashMap
        db.retain(|_, entry| !entry.is_expired());
    }
}

// =========================================================================
// KHỐI 4: XỬ LÝ TỪNG KẾT NỐI TCP (GIỮ NGUYÊN)
// =========================================================================
async fn handle_client(mut stream: TcpStream, peer: std::net::SocketAddr, db: Db) {
    let mut buf = BytesMut::with_capacity(4096);

    loop {
        loop {
            match parse_resp(&buf) {
                Ok(Some((frame, consumed))) => {
                    buf.advance(consumed);
                    let resp = execute_command(frame, &db);
                    if stream.write_all(&resp.encode()).await.is_err() {
                        return;
                    }
                }
                Ok(None) => break,
                Err(e) => {
                    let err_resp = RespValue::Error(format!("ERR {}", e));
                    let _ = stream.write_all(&err_resp.encode()).await;
                    return;
                }
            }
        }

        match stream.read_buf(&mut buf).await {
            Ok(0) => return,
            Ok(_) => {}
            Err(e) => {
                eprintln!("[{}] Loi IO: {}", peer, e);
                return;
            }
        }
    }
}

#[tokio::main]
async fn main() -> tokio::io::Result<()> {
    let listener = TcpListener::bind(LISTEN_ADDR).await?;
    let db: Db = Arc::new(DashMap::new());

    // [MỚI] Khởi chạy luồng dọn key hết hạn chạy ngầm song song với Server
    let janitor_db = Arc::clone(&db);
    tokio::spawn(async move {
        run_ttl_janitor(janitor_db).await;
    });

    println!("[kv-broker] Mini Redis (RESP + TTL) dang lang nghe tai {}", LISTEN_ADDR);
    println!("[kv-broker] Lenh ho tro: PING | ECHO | SET [EX] | GET | EXPIRE | TTL | DEL\n");

    loop {
        let (stream, peer) = listener.accept().await?;
        let db_clone = Arc::clone(&db);
        tokio::spawn(async move {
            handle_client(stream, peer, db_clone).await;
        });
    }
}

// Test nhanh Bước 2 bằng PowerShell:
// Cửa sổ 1: Chạy cargo run.

// Cửa sổ 2: Đặt key node1 sống đúng 3 giây, kiểm tra TTL, ngủ 4 giây rồi GET lại:

// PowerShell


// $tcp = New-Object System.Net.Sockets.TcpClient("127.0.0.1", 16379)
// $s = $tcp.GetStream()
// $w = New-Object System.IO.StreamWriter($s); $w.AutoFlush = $true
// $r = New-Object System.IO.StreamReader($s)

// # 1. SET node1 online EX 3 -> +OK
// $w.Write("*5`r`n`$3`r`nSET`r`n`$5`r`nnode1`r`n`$6`r`nonline`r`n`$2`r`nEX`r`n`$1`r`n3`r`n")
// "SET: " + $r.ReadLine()

// # 2. TTL node1 -> :2 hoặc :3
// $w.Write("*2`r`n`$3`r`nTTL`r`n`$5`r`nnode1`r`n")
// "TTL truoc khi het han: " + $r.ReadLine()

// # 3. Ngủ 4 giây rồi GET & TTL lại -> $-1 (Null) và :-2 (không tồn tại)
// Start-Sleep -Seconds 4
// $w.Write("*2`r`n`$3`r`nGET`r`n`$5`r`nnode1`r`n")
// "GET sau 4s: " + $r.ReadLine()
// $w.Write("*2`r`n`$3`r`nTTL`r`n`$5`r`nnode1`r`n")
// "TTL sau 4s: " + $r.ReadLine()

// $tcp.Close()
// Chạy thử xong báo mình để sang Bước 3: PUB/SUB Event Bus (PUBLISH / SUBSCRIBE bằng tokio::sync::broadcast)!
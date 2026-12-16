// Sang Bước 2 của mini-redis-resp: nâng cấp kho lưu trữ hỗ trợ hết hạn khóa (SET ... EX, EXPIRE, TTL) kết hợp cả xóa thụ động lẫn task dọn dẹp nền, đồng thời bổ sung kiểu danh sách (LPUSH, RPUSH, LRANGE).

use bytes::Bytes;
use std::collections::{HashMap, VecDeque}; // [M] Thêm VecDeque để hỗ trợ thêm/đọc 2 đầu cho kiểu List (LPUSH/RPUSH)
use std::env;
use std::error::Error;
use std::io;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant}; // [M] Theo dõi mốc thời gian hết hạn (TTL) cho từng key
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::RwLock;

#[derive(Debug, Clone)]
enum RespValue {
    SimpleString(String),
    Error(String),
    Integer(i64),
    BulkString(Option<Bytes>),
    Array(Vec<RespValue>),
}

impl RespValue {
    fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        match self {
            RespValue::SimpleString(s) => {
                out.push(b'+');
                out.extend_from_slice(s.as_bytes());
                out.extend_from_slice(b"\r\n");
            }
            RespValue::Error(e) => {
                out.push(b'-');
                out.extend_from_slice(e.as_bytes());
                out.extend_from_slice(b"\r\n");
            }
            RespValue::Integer(n) => {
                out.push(b':');
                out.extend_from_slice(n.to_string().as_bytes());
                out.extend_from_slice(b"\r\n");
            }
            RespValue::BulkString(None) => {
                out.extend_from_slice(b"$-1\r\n");
            }
            RespValue::BulkString(Some(b)) => {
                out.push(b'$');
                out.extend_from_slice(b.len().to_string().as_bytes());
                out.extend_from_slice(b"\r\n");
                out.extend_from_slice(b);
                out.extend_from_slice(b"\r\n");
            }
            RespValue::Array(items) => {
                out.push(b'*');
                out.extend_from_slice(items.len().to_string().as_bytes());
                out.extend_from_slice(b"\r\n");
                for item in items {
                    out.extend_from_slice(&item.encode());
                }
            }
        }
        out
    }

    fn as_str(&self) -> Option<String> {
        match self {
            RespValue::BulkString(Some(b)) => Some(String::from_utf8_lossy(b).to_string()),
            RespValue::SimpleString(s) => Some(s.clone()),
            _ => None,
        }
    }

    fn into_bytes(self) -> Option<Bytes> {
        match self {
            RespValue::BulkString(Some(b)) => Some(b),
            RespValue::SimpleString(s) => Some(Bytes::from(s)),
            _ => None,
        }
    }
}

async fn read_crlf_line<R: AsyncBufReadExt + Unpin>(reader: &mut R) -> io::Result<Option<String>> {
    let mut line = String::new();
    let n = reader.read_line(&mut line).await?;
    if n == 0 {
        return Ok(None);
    }
    while line.ends_with('\n') || line.ends_with('\r') {
        line.pop();
    }
    Ok(Some(line))
}

fn parse_resp<'a, R: AsyncBufReadExt + Unpin + Send>(
    reader: &'a mut R,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = io::Result<Option<RespValue>>> + Send + 'a>> {
    Box::pin(async move {
        let Some(line) = read_crlf_line(reader).await? else {
            return Ok(None);
        };
        if line.is_empty() {
            return Ok(None);
        }

        let mut chars = line.chars();
        let prefix = chars.next().unwrap();
        let rest = chars.as_str();

        match prefix {
            '+' => Ok(Some(RespValue::SimpleString(rest.to_string()))),
            '-' => Ok(Some(RespValue::Error(rest.to_string()))),
            ':' => {
                let n = rest.parse::<i64>().map_err(|_| {
                    io::Error::new(io::ErrorKind::InvalidData, "So nguyen RESP2 khong hop le")
                })?;
                Ok(Some(RespValue::Integer(n)))
            }
            '$' => {
                let len = rest.parse::<isize>().map_err(|_| {
                    io::Error::new(io::ErrorKind::InvalidData, "Do dai BulkString khong hop le")
                })?;
                if len < 0 {
                    return Ok(Some(RespValue::BulkString(None)));
                }
                let mut buf = vec![0u8; len as usize];
                reader.read_exact(&mut buf).await?;
                let mut crlf = [0u8; 2];
                reader.read_exact(&mut crlf).await?;
                Ok(Some(RespValue::BulkString(Some(Bytes::from(buf)))))
            }
            '*' => {
                let count = rest.parse::<isize>().map_err(|_| {
                    io::Error::new(io::ErrorKind::InvalidData, "Do dai Array khong hop le")
                })?;
                if count <= 0 {
                    return Ok(Some(RespValue::Array(Vec::new())));
                }
                let mut items = Vec::with_capacity(count as usize);
                for _ in 0..count {
                    match parse_resp(reader).await? {
                        Some(v) => items.push(v),
                        None => {
                            return Err(io::Error::new(
                                io::ErrorKind::UnexpectedEof,
                                "Array RESP2 bi cat cut giua chung",
                            ));
                        }
                    }
                }
                Ok(Some(RespValue::Array(items)))
            }
            _ => {
                let parts = line
                    .split_whitespace()
                    .map(|s| RespValue::BulkString(Some(Bytes::from(s.to_string()))))
                    .collect();
                Ok(Some(RespValue::Array(parts)))
            }
        }
    })
}

// [M] Phân biệt kiểu dữ liệu lưu trong mỗi key (String hoặc List)
#[derive(Debug, Clone)]
enum ValueType { // [M]
    String(Bytes), // [M]
    List(VecDeque<Bytes>), // [M]
} // [M]

// [M] Mỗi mục trong DB gồm giá trị + thời điểm hết hạn tùy chọn
#[derive(Debug, Clone)]
struct Entry { // [M]
    value: ValueType, // [M]
    expires_at: Option<Instant>, // [M]
} // [M]

impl Entry { // [M]
    fn is_expired(&self) -> bool { // [M] Kiểm tra key đã quá hạn chưa
        self.expires_at.map_or(false, |t| Instant::now() >= t) // [M]
    } // [M]
} // [M]

type Db = Arc<RwLock<HashMap<String, Entry>>>; // [M] Đổi value từ Bytes sang Entry

// [M] Xóa thụ động nếu key đã hết hạn trước khi đọc/ghi
fn purge_if_expired(map: &mut HashMap<String, Entry>, key: &str) { // [M]
    if map.get(key).map_or(false, Entry::is_expired) { // [M]
        map.remove(key); // [M]
    } // [M]
} // [M]

async fn execute_command(args: Vec<RespValue>, db: &Db) -> RespValue {
    if args.is_empty() {
        return RespValue::Error("ERR lenh rong".to_string());
    }

    let Some(cmd_raw) = args[0].as_str() else {
        return RespValue::Error("ERR ten lenh khong hop le".to_string());
    };
    let cmd = cmd_raw.to_uppercase();

    match cmd.as_str() {
        "PING" => {
            if args.len() > 1 {
                if let Some(msg) = args[1].clone().into_bytes() {
                    return RespValue::BulkString(Some(msg));
                }
            }
            RespValue::SimpleString("PONG".to_string())
        }

        // [M] SET key value [EX seconds]
        "SET" => {
            if args.len() < 3 {
                return RespValue::Error("ERR wrong number of arguments for 'set' command".to_string());
            }
            let Some(key) = args[1].as_str() else {
                return RespValue::Error("ERR key khong hop le".to_string());
            };
            let Some(val) = args[2].clone().into_bytes() else {
                return RespValue::Error("ERR value khong hop le".to_string());
            };

            let mut expires_at = None; // [M]
            if args.len() >= 5 { // [M] Hỗ trợ tùy chọn EX <giây>
                let opt = args[3].as_str().unwrap_or_default().to_uppercase(); // [M]
                if opt == "EX" { // [M]
                    match args[4].as_str().and_then(|s| s.parse::<u64>().ok()) { // [M]
                        Some(secs) => expires_at = Some(Instant::now() + Duration::from_secs(secs)), // [M]
                        None => return RespValue::Error("ERR value is not an integer or out of range".to_string()), // [M]
                    } // [M]
                } // [M]
            } // [M]

            db.write().await.insert( // [M]
                key,
                Entry {
                    value: ValueType::String(val),
                    expires_at,
                },
            );
            RespValue::SimpleString("OK".to_string())
        }

        // [M] GET key (kiểm tra hết hạn và báo WRONGTYPE nếu key là List)
        "GET" => {
            if args.len() != 2 {
                return RespValue::Error("ERR wrong number of arguments for 'get' command".to_string());
            }
            let Some(key) = args[1].as_str() else {
                return RespValue::Error("ERR key khong hop le".to_string());
            };

            let mut map = db.write().await; // [M]
            purge_if_expired(&mut map, &key); // [M]
            match map.get(&key) { // [M]
                Some(entry) => match &entry.value { // [M]
                    ValueType::String(b) => RespValue::BulkString(Some(b.clone())), // [M]
                    ValueType::List(_) => RespValue::Error( // [M]
                        "WRONGTYPE Operation against a key holding the wrong kind of value".to_string(),
                    ),
                },
                None => RespValue::BulkString(None), // [M]
            }
        }

        "DEL" => {
            if args.len() < 2 {
                return RespValue::Error("ERR wrong number of arguments for 'del' command".to_string());
            }
            let mut map = db.write().await;
            let mut removed = 0_i64;
            for arg in &args[1..] {
                if let Some(key) = arg.as_str() {
                    if map.remove(&key).is_some() {
                        removed += 1;
                    }
                }
            }
            RespValue::Integer(removed)
        }

        // [M] EXPIRE key seconds -> trả về :1 nếu đặt thành công, :0 nếu key không tồn tại
        "EXPIRE" => { // [M]
            if args.len() != 3 { // [M]
                return RespValue::Error("ERR wrong number of arguments for 'expire' command".to_string()); // [M]
            } // [M]
            let Some(key) = args[1].as_str() else { // [M]
                return RespValue::Error("ERR key khong hop le".to_string()); // [M]
            }; // [M]
            let Some(secs) = args[2].as_str().and_then(|s| s.parse::<u64>().ok()) else { // [M]
                return RespValue::Error("ERR value is not an integer or out of range".to_string()); // [M]
            }; // [M]

            let mut map = db.write().await; // [M]
            purge_if_expired(&mut map, &key); // [M]
            if let Some(entry) = map.get_mut(&key) { // [M]
                entry.expires_at = Some(Instant::now() + Duration::from_secs(secs)); // [M]
                RespValue::Integer(1) // [M]
            } else { // [M]
                RespValue::Integer(0) // [M]
            } // [M]
        } // [M]

        // [M] TTL key -> trả về số giây còn lại, -1 nếu không có hạn, -2 nếu key không tồn tại
        "TTL" => { // [M]
            if args.len() != 2 { // [M]
                return RespValue::Error("ERR wrong number of arguments for 'ttl' command".to_string()); // [M]
            } // [M]
            let Some(key) = args[1].as_str() else { // [M]
                return RespValue::Error("ERR key khong hop le".to_string()); // [M]
            }; // [M]

            let mut map = db.write().await; // [M]
            purge_if_expired(&mut map, &key); // [M]
            match map.get(&key) { // [M]
                None => RespValue::Integer(-2), // [M] Chuẩn Redis: -2 = key không tồn tại
                Some(entry) => match entry.expires_at { // [M]
                    None => RespValue::Integer(-1), // [M] Chuẩn Redis: -1 = key không đặt TTL
                    Some(exp) => { // [M]
                        let rem = exp.saturating_duration_since(Instant::now()).as_secs() as i64; // [M]
                        RespValue::Integer(rem) // [M]
                    } // [M]
                }, // [M]
            } // [M]
        } // [M]

        // [M] LPUSH / RPUSH key value [value ...] -> trả về độ dài mới của List
        "LPUSH" | "RPUSH" => { // [M]
            if args.len() < 3 { // [M]
                return RespValue::Error("ERR wrong number of arguments for push command".to_string()); // [M]
            } // [M]
            let Some(key) = args[1].as_str() else { // [M]
                return RespValue::Error("ERR key khong hop le".to_string()); // [M]
            }; // [M]

            let mut map = db.write().await; // [M]
            purge_if_expired(&mut map, &key); // [M]
            let entry = map.entry(key).or_insert_with(|| Entry { // [M]
                value: ValueType::List(VecDeque::new()), // [M]
                expires_at: None, // [M]
            }); // [M]

            match &mut entry.value { // [M]
                ValueType::List(list) => { // [M]
                    for arg in args.into_iter().skip(2) { // [M]
                        if let Some(b) = arg.into_bytes() { // [M]
                            if cmd == "LPUSH" { // [M]
                                list.push_front(b); // [M] Đẩy vào đầu danh sách
                            } else { // [M]
                                list.push_back(b); // [M] Đẩy vào cuối danh sách
                            } // [M]
                        } // [M]
                    } // [M]
                    RespValue::Integer(list.len() as i64) // [M]
                } // [M]
                ValueType::String(_) => RespValue::Error( // [M]
                    "WRONGTYPE Operation against a key holding the wrong kind of value".to_string(),
                ),
            } // [M]
        } // [M]

        // [M] LRANGE key start stop -> hỗ trợ chỉ số âm (vd: 0 -1 lấy toàn bộ List)
        "LRANGE" => { // [M]
            if args.len() != 4 { // [M]
                return RespValue::Error("ERR wrong number of arguments for 'lrange' command".to_string()); // [M]
            } // [M]
            let Some(key) = args[1].as_str() else { // [M]
                return RespValue::Error("ERR key khong hop le".to_string()); // [M]
            }; // [M]
            let (Some(start_raw), Some(stop_raw)) = ( // [M]
                args[2].as_str().and_then(|s| s.parse::<isize>().ok()), // [M]
                args[3].as_str().and_then(|s| s.parse::<isize>().ok()), // [M]
            ) else { // [M]
                return RespValue::Error("ERR value is not an integer or out of range".to_string()); // [M]
            }; // [M]

            let mut map = db.write().await; // [M]
            purge_if_expired(&mut map, &key); // [M]
            match map.get(&key) { // [M]
                None => RespValue::Array(Vec::new()), // [M]
                Some(entry) => match &entry.value { // [M]
                    ValueType::String(_) => RespValue::Error( // [M]
                        "WRONGTYPE Operation against a key holding the wrong kind of value".to_string(),
                    ),
                    ValueType::List(list) => { // [M]
                        let len = list.len() as isize; // [M]
                        if len == 0 { // [M]
                            return RespValue::Array(Vec::new()); // [M]
                        } // [M]
                        // [M] Quy đổi chỉ số âm (-1 = phần tử cuối) về chỉ số dương hợp lệ
                        let start = if start_raw < 0 { (len + start_raw).max(0) } else { start_raw }; // [M]
                        let stop = if stop_raw < 0 { len + stop_raw } else { stop_raw.min(len - 1) }; // [M]
                        if start > stop || start >= len { // [M]
                            return RespValue::Array(Vec::new()); // [M]
                        } // [M]
                        let items = list // [M]
                            .iter() // [M]
                            .skip(start as usize) // [M]
                            .take((stop - start + 1) as usize) // [M]
                            .map(|b| RespValue::BulkString(Some(b.clone()))) // [M]
                            .collect(); // [M]
                        RespValue::Array(items) // [M]
                    } // [M]
                }, // [M]
            } // [M]
        } // [M]

        "COMMAND" => RespValue::Array(Vec::new()),
        other => RespValue::Error(format!("ERR unknown command '{other}'")),
    }
}

async fn handle_connection(stream: TcpStream, db: Db) -> Result<(), Box<dyn Error + Send + Sync>> {
    let peer = stream.peer_addr()?;
    let (read_half, mut write_half) = stream.into_split();
    let mut reader = BufReader::new(read_half);
    println!("[MINI-REDIS] Client ket noi: {peer}");

    while let Some(frame) = parse_resp(&mut reader).await? {
        let resp = match frame {
            RespValue::Array(args) => execute_command(args, &db).await,
            _ => RespValue::Error("ERR giao thuc yeu cau mang lenh RESP2 Array".to_string()),
        };

        write_half.write_all(&resp.encode()).await?;
        write_half.flush().await?;
    }

    println!("[MINI-REDIS] Client ngat ket noi: {peer}");
    Ok(())
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let addr: SocketAddr = env::args()
        .nth(1)
        .unwrap_or_else(|| "127.0.0.1:16379".to_string())
        .parse()?;

    let listener = TcpListener::bind(addr).await?;
    let db: Db = Arc::new(RwLock::new(HashMap::new()));

    // [M] Task dọn dẹp nền chạy mỗi 1 giây để thu hồi bộ nhớ các key đã hết hạn TTL
    let gc_db = Arc::clone(&db); // [M]
    tokio::spawn(async move { // [M]
        let mut interval = tokio::time::interval(Duration::from_secs(1)); // [M]
        loop { // [M]
            interval.tick().await; // [M]
            let mut map = gc_db.write().await; // [M]
            map.retain(|_, entry| !entry.is_expired()); // [M]
        } // [M]
    }); // [M]

    println!("[MINI-REDIS RESP2] Dang lang nghe TCP tai {addr} (TTL + List: ON)"); // [M]

    loop {
        let (stream, _) = listener.accept().await?;
        let db_ref = Arc::clone(&db);
        tokio::spawn(async move {
            if let Err(e) = handle_connection(stream, db_ref).await {
                eprintln!("[REDIS ERR] {e}");
            }
        });
    }
}

// 2. Chạy và kiểm tra TTL & List trên 2 cửa sổ PowerShell
// Terminal 1 (Khởi động Mini-Redis):
// cargo run
// Terminal 2 (Test SET ... EX, TTL, LPUSH, RPUSH, LRANGE bằng PowerShell thuần — dùng Inline Command cho gọn):
// $c = [System.Net.Sockets.TcpClient]::new("127.0.0.1", 16379)
// $s = $c.GetStream()
// $w = [System.IO.StreamWriter]::new($s); $w.AutoFlush = $true
// $r = [System.IO.StreamReader]::new($s)

// # 1. Test TTL: đặt session hết hạn sau 3 giây, kiểm tra TTL
// $w.Write("SET session1 active EX 3`r`nTTL session1`r`n")
// Write-Host "SET:" $r.ReadLine() "| TTL:" $r.ReadLine()

// # 2. Test List: đẩy phần tử vào 2 đầu rồi đọc toàn bộ bằng LRANGE 0 -1
// $w.Write("RPUSH tasks build test`r`nLPUSH tasks init`r`nLRANGE tasks 0 -1`r`n")
// Write-Host "RPUSH:" $r.ReadLine() "| LPUSH:" $r.ReadLine()
// Write-Host "LRANGE:" $r.ReadLine()
// 1..6 | ForEach-Object { Write-Host " " $r.ReadLine() }

// # 3. Đợi 4 giây cho session1 hết hạn rồi GET lại -> nhận $-1 (Null)
// Start-Sleep -Seconds 4
// $w.Write("GET session1`r`nTTL session1`r`n")
// Write-Host "Sau 4s -> GET:" $r.ReadLine() "| TTL:" $r.ReadLine()
// $c.Close()

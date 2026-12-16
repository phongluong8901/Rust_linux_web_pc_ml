use bytes::Bytes; // Kiểu bộ đệm byte chia sẻ zero-copy cho giá trị lưu trong DB
use std::collections::HashMap; // Kho lưu trữ Key-Value trong RAM
use std::env; // Đọc tham số địa chỉ bind
use std::error::Error; // Kiểu lỗi tổng quát Box<dyn Error>
use std::io; // Xử lý lỗi I/O và EOF
use std::net::SocketAddr; // Địa chỉ IP:Port lắng nghe TCP
use std::sync::Arc; // Chia sẻ Db an toàn giữa các task kết nối
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader}; // Đọc/ghi khung RESP2 trên TCP
use tokio::net::{TcpListener, TcpStream}; // Socket TCP bất đồng bộ
use tokio::sync::RwLock; // Khóa đọc/ghi cho bảng Key-Value

// 5 kiểu dữ liệu chuẩn của giao thức RESP2
#[derive(Debug, Clone)]
enum RespValue {
    SimpleString(String),     // +OK\r\n
    Error(String),            // -ERR message\r\n
    Integer(i64),             // :1000\r\n
    BulkString(Option<Bytes>),// $5\r\nhello\r\n hoặc $-1\r\n (Null)
    Array(Vec<RespValue>),    // *2\r\n$3\r\nGET\r\n$3\r\nfoo\r\n
}

impl RespValue {
    // Mã hóa RespValue thành mảng byte đúng chuẩn RESP2 để gửi ra TCP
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
                // Null Bulk String chuẩn RESP2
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

    // Trích xuất chuỗi UTF-8 từ BulkString hoặc SimpleString (dùng khi đọc tên lệnh và key)
    fn as_str(&self) -> Option<String> {
        match self {
            RespValue::BulkString(Some(b)) => Some(String::from_utf8_lossy(b).to_string()),
            RespValue::SimpleString(s) => Some(s.clone()),
            _ => None,
        }
    }

    // Trích xuất Bytes thô (binary-safe) cho phần value của lệnh SET
    fn into_bytes(self) -> Option<Bytes> {
        match self {
            RespValue::BulkString(Some(b)) => Some(b),
            RespValue::SimpleString(s) => Some(Bytes::from(s)),
            _ => None,
        }
    }
}

// Đọc 1 dòng kết thúc bằng \r\n và cắt bỏ ký tự xuống dòng
async fn read_crlf_line<R: AsyncBufReadExt + Unpin>(reader: &mut R) -> io::Result<Option<String>> {
    let mut line = String::new();
    let n = reader.read_line(&mut line).await?;
    if n == 0 {
        return Ok(None); // Client đóng kết nối sạch (EOF)
    }
    while line.ends_with('\n') || line.ends_with('\r') {
        line.pop();
    }
    Ok(Some(line))
}

// Giải mã đệ quy 1 khung RESP2 hoàn chỉnh từ luồng TCP (hỗ trợ cả lệnh inline như "PING\r\n")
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
                // Đọc đúng `len` byte dữ liệu + 2 byte "\r\n" kết thúc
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
                // Hỗ trợ Inline Command (vd: gõ trực tiếp "PING" hoặc "SET a 1" qua telnet/nc)
                let parts = line
                    .split_whitespace()
                    .map(|s| RespValue::BulkString(Some(Bytes::from(s.to_string()))))
                    .collect();
                Ok(Some(RespValue::Array(parts)))
            }
        }
    })
}

type Db = Arc<RwLock<HashMap<String, Bytes>>>;

// Thực thi 1 lệnh Redis đã được parse thành mảng đối số
async fn execute_command(args: Vec<RespValue>, db: &Db) -> RespValue {
    if args.is_empty() {
        return RespValue::Error("ERR lenh rong".to_string());
    }

    let Some(cmd_raw) = args[0].as_str() else {
        return RespValue::Error("ERR ten lenh khong hop le".to_string());
    };
    let cmd = cmd_raw.to_uppercase();

    match cmd.as_str() {
        // PING [message]
        "PING" => {
            if args.len() > 1 {
                if let Some(msg) = args[1].clone().into_bytes() {
                    return RespValue::BulkString(Some(msg));
                }
            }
            RespValue::SimpleString("PONG".to_string())
        }

        // SET key value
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
            db.write().await.insert(key, val);
            RespValue::SimpleString("OK".to_string())
        }

        // GET key
        "GET" => {
            if args.len() != 2 {
                return RespValue::Error("ERR wrong number of arguments for 'get' command".to_string());
            }
            let Some(key) = args[1].as_str() else {
                return RespValue::Error("ERR key khong hop le".to_string());
            };
            let val = db.read().await.get(&key).cloned();
            RespValue::BulkString(val)
        }

        // DEL key [key ...]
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

        // COMMAND (redis-cli thường tự động gọi lệnh này ngay khi vừa kết nối)
        "COMMAND" => RespValue::Array(Vec::new()),

        other => RespValue::Error(format!("ERR unknown command '{other}'")),
    }
}

// Xử lý vòng đời 1 kết nối TCP Client (hỗ trợ gửi nhiều lệnh liên tiếp / pipelining)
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
    println!("[MINI-REDIS RESP2] Dang lang nghe TCP tai {addr}");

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


// 4. Chạy và kiểm tra trên 2 cửa sổ PowerShell
// Terminal 1 (Chạy Mini-Redis Server):
// cargo run
// Terminal 2 (Test bằng redis-cli nếu có sẵn, hoặc chạy nhanh script PowerShell gửi thẳng khung RESP2 qua TCP):
// # Cách 1: Nếu máy có redis-cli
// # redis-cli -p 16379

// # Cách 2: Gửi thẳng RESP2 pipeline (PING, SET, GET, DEL) bằng PowerShell thuần
// $c = [System.Net.Sockets.TcpClient]::new("127.0.0.1", 16379)
// $s = $c.GetStream()
// $w = [System.IO.StreamWriter]::new($s); $w.AutoFlush = $true
// $r = [System.IO.StreamReader]::new($s)
// $w.Write("*1`r`n`$4`r`nPING`r`n*3`r`n`$3`r`nSET`r`n`$5`r`nnode1`r`n`$6`r`nonline`r`n*2`r`n`$3`r`nGET`r`n`$5`r`nnode1`r`n")
// 1..4 | ForEach-Object { $r.ReadLine() }
// $c.Close()

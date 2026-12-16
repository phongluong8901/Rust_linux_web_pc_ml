// Sang Bước 3 (bước cuối của mini-redis-resp): hiện thực Pub/Sub chuẩn Redis (SUBSCRIBE, PUBLISH) bằng tokio::sync::broadcast — khi một Client gọi SUBSCRIBE, kết nối chuyển sang chế độ lắng nghe và nhận ngay các gói tin đẩy về theo đúng định dạng mảng 3 phần tử ["message", channel, payload] của RESP2.

use bytes::Bytes;
use std::collections::{HashMap, VecDeque};
use std::env;
use std::error::Error;
use std::io;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{broadcast, mpsc, RwLock}; // [M] Thêm broadcast (kênh Pub/Sub) và mpsc (gom tin từ nhiều channel về 1 socket)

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

#[derive(Debug, Clone)]
enum ValueType {
    String(Bytes),
    List(VecDeque<Bytes>),
}

#[derive(Debug, Clone)]
struct Entry {
    value: ValueType,
    expires_at: Option<Instant>,
}

impl Entry {
    fn is_expired(&self) -> bool {
        self.expires_at.map_or(false, |t| Instant::now() >= t)
    }
}

type Db = Arc<RwLock<HashMap<String, Entry>>>;
// [M] Kho kênh Pub/Sub: ánh xạ Tên Channel -> broadcast::Sender để phát đồng loạt tới mọi Subscriber
type PubSub = Arc<RwLock<HashMap<String, broadcast::Sender<Bytes>>>>; // [M]

fn purge_if_expired(map: &mut HashMap<String, Entry>, key: &str) {
    if map.get(key).map_or(false, Entry::is_expired) {
        map.remove(key);
    }
}

async fn execute_command(args: Vec<RespValue>, db: &Db, pubsub: &PubSub) -> RespValue { // [M] Nhận thêm tham số pubsub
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

            let mut expires_at = None;
            if args.len() >= 5 {
                let opt = args[3].as_str().unwrap_or_default().to_uppercase();
                if opt == "EX" {
                    match args[4].as_str().and_then(|s| s.parse::<u64>().ok()) {
                        Some(secs) => expires_at = Some(Instant::now() + Duration::from_secs(secs)),
                        None => return RespValue::Error("ERR value is not an integer or out of range".to_string()),
                    }
                }
            }

            db.write().await.insert(
                key,
                Entry {
                    value: ValueType::String(val),
                    expires_at,
                },
            );
            RespValue::SimpleString("OK".to_string())
        }

        "GET" => {
            if args.len() != 2 {
                return RespValue::Error("ERR wrong number of arguments for 'get' command".to_string());
            }
            let Some(key) = args[1].as_str() else {
                return RespValue::Error("ERR key khong hop le".to_string());
            };

            let mut map = db.write().await;
            purge_if_expired(&mut map, &key);
            match map.get(&key) {
                Some(entry) => match &entry.value {
                    ValueType::String(b) => RespValue::BulkString(Some(b.clone())),
                    ValueType::List(_) => RespValue::Error(
                        "WRONGTYPE Operation against a key holding the wrong kind of value".to_string(),
                    ),
                },
                None => RespValue::BulkString(None),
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

        "EXPIRE" => {
            if args.len() != 3 {
                return RespValue::Error("ERR wrong number of arguments for 'expire' command".to_string());
            }
            let Some(key) = args[1].as_str() else {
                return RespValue::Error("ERR key khong hop le".to_string());
            };
            let Some(secs) = args[2].as_str().and_then(|s| s.parse::<u64>().ok()) else {
                return RespValue::Error("ERR value is not an integer or out of range".to_string());
            };

            let mut map = db.write().await;
            purge_if_expired(&mut map, &key);
            if let Some(entry) = map.get_mut(&key) {
                entry.expires_at = Some(Instant::now() + Duration::from_secs(secs));
                RespValue::Integer(1)
            } else {
                RespValue::Integer(0)
            }
        }

        "TTL" => {
            if args.len() != 2 {
                return RespValue::Error("ERR wrong number of arguments for 'ttl' command".to_string());
            }
            let Some(key) = args[1].as_str() else {
                return RespValue::Error("ERR key khong hop le".to_string());
            };

            let mut map = db.write().await;
            purge_if_expired(&mut map, &key);
            match map.get(&key) {
                None => RespValue::Integer(-2),
                Some(entry) => match entry.expires_at {
                    None => RespValue::Integer(-1),
                    Some(exp) => {
                        let rem = exp.saturating_duration_since(Instant::now()).as_secs() as i64;
                        RespValue::Integer(rem)
                    }
                },
            }
        }

        "LPUSH" | "RPUSH" => {
            if args.len() < 3 {
                return RespValue::Error("ERR wrong number of arguments for push command".to_string());
            }
            let Some(key) = args[1].as_str() else {
                return RespValue::Error("ERR key khong hop le".to_string());
            };

            let mut map = db.write().await;
            purge_if_expired(&mut map, &key);
            let entry = map.entry(key).or_insert_with(|| Entry {
                value: ValueType::List(VecDeque::new()),
                expires_at: None,
            });

            match &mut entry.value {
                ValueType::List(list) => {
                    for arg in args.into_iter().skip(2) {
                        if let Some(b) = arg.into_bytes() {
                            if cmd == "LPUSH" {
                                list.push_front(b);
                            } else {
                                list.push_back(b);
                            }
                        }
                    }
                    RespValue::Integer(list.len() as i64)
                }
                ValueType::String(_) => RespValue::Error(
                    "WRONGTYPE Operation against a key holding the wrong kind of value".to_string(),
                ),
            }
        }

        "LRANGE" => {
            if args.len() != 4 {
                return RespValue::Error("ERR wrong number of arguments for 'lrange' command".to_string());
            }
            let Some(key) = args[1].as_str() else {
                return RespValue::Error("ERR key khong hop le".to_string());
            };
            let (Some(start_raw), Some(stop_raw)) = (
                args[2].as_str().and_then(|s| s.parse::<isize>().ok()),
                args[3].as_str().and_then(|s| s.parse::<isize>().ok()),
            ) else {
                return RespValue::Error("ERR value is not an integer or out of range".to_string());
            };

            let mut map = db.write().await;
            purge_if_expired(&mut map, &key);
            match map.get(&key) {
                None => RespValue::Array(Vec::new()),
                Some(entry) => match &entry.value {
                    ValueType::String(_) => RespValue::Error(
                        "WRONGTYPE Operation against a key holding the wrong kind of value".to_string(),
                    ),
                    ValueType::List(list) => {
                        let len = list.len() as isize;
                        if len == 0 {
                            return RespValue::Array(Vec::new());
                        }
                        let start = if start_raw < 0 { (len + start_raw).max(0) } else { start_raw };
                        let stop = if stop_raw < 0 { len + stop_raw } else { stop_raw.min(len - 1) };
                        if start > stop || start >= len {
                            return RespValue::Array(Vec::new());
                        }
                        let items = list
                            .iter()
                            .skip(start as usize)
                            .take((stop - start + 1) as usize)
                            .map(|b| RespValue::BulkString(Some(b.clone())))
                            .collect();
                        RespValue::Array(items)
                    }
                },
            }
        }

        // [M] PUBLISH channel message -> đẩy tin tới mọi Subscriber đang lắng nghe channel, trả về số người nhận
        "PUBLISH" => { // [M]
            if args.len() != 3 { // [M]
                return RespValue::Error("ERR wrong number of arguments for 'publish' command".to_string()); // [M]
            } // [M]
            let Some(channel) = args[1].as_str() else { // [M]
                return RespValue::Error("ERR channel khong hop le".to_string()); // [M]
            }; // [M]
            let Some(msg) = args[2].clone().into_bytes() else { // [M]
                return RespValue::Error("ERR message khong hop le".to_string()); // [M]
            }; // [M]

            let channels = pubsub.read().await; // [M]
            let delivered = match channels.get(&channel) { // [M]
                Some(tx) => tx.send(msg).unwrap_or(0) as i64, // [M] Trả về số Subscriber thực sự nhận được tin
                None => 0, // [M] Chưa có ai đăng ký channel này
            }; // [M]
            RespValue::Integer(delivered) // [M]
        } // [M]

        "COMMAND" => RespValue::Array(Vec::new()),
        other => RespValue::Error(format!("ERR unknown command '{other}'")),
    }
}

// [M] Chuyển kết nối sang chế độ Pub/Sub: đăng ký các channel và đẩy liên tục ["message", ch, payload] xuống Client
async fn enter_subscribe_mode( // [M]
    channels_to_sub: Vec<String>,
    reader: &mut BufReader<tokio::net::tcp::OwnedReadHalf>,
    write_half: &mut tokio::net::tcp::OwnedWriteHalf,
    pubsub: &PubSub,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let (out_tx, mut out_rx) = mpsc::channel::<RespValue>(64); // [M] Kênh gom tin từ nhiều channel về chung 1 socket
    let mut forward_tasks = Vec::new(); // [M] Lưu handle để hủy sạch khi Client ngắt kết nối
    let mut sub_count = 0_i64; // [M]

    for ch in channels_to_sub { // [M]
        let mut rx = { // [M] Lấy hoặc tạo mới broadcast channel
            let mut map = pubsub.write().await;
            let tx = map
                .entry(ch.clone())
                .or_insert_with(|| broadcast::channel(64).0);
            tx.subscribe()
        };

        sub_count += 1;
        // [M] Phản hồi xác nhận chuẩn Redis: *3\r\n$9\r\nsubscribe\r\n$<len>\r\n<ch>\r\n:<count>\r\n
        let ack = RespValue::Array(vec![
            RespValue::BulkString(Some(Bytes::from_static(b"subscribe"))),
            RespValue::BulkString(Some(Bytes::from(ch.clone()))),
            RespValue::Integer(sub_count),
        ]);
        write_half.write_all(&ack.encode()).await?;
        write_half.flush().await?;

        // [M] Task nền lắng nghe channel này và chuyển tiếp về out_tx
        let tx_clone = out_tx.clone();
        let ch_name = ch.clone();
        forward_tasks.push(tokio::spawn(async move {
            while let Ok(payload) = rx.recv().await {
                let msg_frame = RespValue::Array(vec![
                    RespValue::BulkString(Some(Bytes::from_static(b"message"))),
                    RespValue::BulkString(Some(Bytes::from(ch_name.clone()))),
                    RespValue::BulkString(Some(payload)),
                ]);
                if tx_clone.send(msg_frame).await.is_err() {
                    break;
                }
            }
        }));
    }

    // [M] Vòng lặp đồng thời: vừa đẩy tin nhận được xuống socket, vừa theo dõi xem Client có đóng kết nối không
    loop {
        tokio::select! {
            Some(msg) = out_rx.recv() => {
                if write_half.write_all(&msg.encode()).await.is_err()
                    || write_half.flush().await.is_err()
                {
                    break;
                }
            }
            res = parse_resp(reader) => {
                match res {
                    Ok(None) | Err(_) => break, // [M] Client đóng kết nối
                    Ok(Some(RespValue::Array(args))) => {
                        let cmd = args.first().and_then(RespValue::as_str).unwrap_or_default().to_uppercase();
                        if cmd == "PING" {
                            let pong = RespValue::Array(vec![
                                RespValue::BulkString(Some(Bytes::from_static(b"pong"))),
                                RespValue::BulkString(Some(Bytes::new())),
                            ]);
                            let _ = write_half.write_all(&pong.encode()).await;
                            let _ = write_half.flush().await;
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    for task in forward_tasks { // [M] Dọn dẹp toàn bộ task lắng nghe khi thoát
        task.abort();
    }
    Ok(())
}

async fn handle_connection(
    stream: TcpStream,
    db: Db,
    pubsub: PubSub, // [M]
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let peer = stream.peer_addr()?;
    let (read_half, mut write_half) = stream.into_split();
    let mut reader = BufReader::new(read_half);
    println!("[MINI-REDIS] Client ket noi: {peer}");

    while let Some(frame) = parse_resp(&mut reader).await? {
        match frame {
            RespValue::Array(args) => {
                // [M] Nếu là lệnh SUBSCRIBE -> chuyển kết nối sang chế độ Pub/Sub
                let is_sub = args
                    .first()
                    .and_then(RespValue::as_str)
                    .map_or(false, |c| c.eq_ignore_ascii_case("SUBSCRIBE"));
                if is_sub {
                    let channels: Vec<String> = args
                        .iter()
                        .skip(1)
                        .filter_map(RespValue::as_str)
                        .collect();
                    if channels.is_empty() {
                        let err = RespValue::Error(
                            "ERR wrong number of arguments for 'subscribe' command".to_string(),
                        );
                        write_half.write_all(&err.encode()).await?;
                        write_half.flush().await?;
                    } else {
                        println!("[PUBSUB] {peer} dang ky kenh: {channels:?}");
                        enter_subscribe_mode(channels, &mut reader, &mut write_half, &pubsub).await?;
                        break; // [M] Thoát sau khi phiên subscribe kết thúc
                    }
                } else {
                    let resp = execute_command(args, &db, &pubsub).await;
                    write_half.write_all(&resp.encode()).await?;
                    write_half.flush().await?;
                }
            }
            _ => {
                let err = RespValue::Error("ERR giao thuc yeu cau mang lenh RESP2 Array".to_string());
                write_half.write_all(&err.encode()).await?;
                write_half.flush().await?;
            }
        }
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
    let pubsub: PubSub = Arc::new(RwLock::new(HashMap::new())); // [M]

    let gc_db = Arc::clone(&db);
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(1));
        loop {
            interval.tick().await;
            let mut map = gc_db.write().await;
            map.retain(|_, entry| !entry.is_expired());
        }
    });

    println!("[MINI-REDIS RESP2] Dang lang nghe TCP tai {addr} (TTL + List + Pub/Sub: ON)"); // [M]

    loop {
        let (stream, _) = listener.accept().await?;
        let db_ref = Arc::clone(&db);
        let pubsub_ref = Arc::clone(&pubsub); // [M]
        tokio::spawn(async move {
            if let Err(e) = handle_connection(stream, db_ref, pubsub_ref).await {
                eprintln!("[REDIS ERR] {e}");
            }
        });
    }
}

// 2. Chạy và kiểm tra Pub/Sub trên 3 cửa sổ PowerShell
// Terminal 1 (Khởi động Mini-Redis):
// cargo run
// Terminal 2 (Subscriber lắng nghe kênh alerts):
// $c = [System.Net.Sockets.TcpClient]::new("127.0.0.1", 16379)
// $s = $c.GetStream()
// $w = [System.IO.StreamWriter]::new($s); $w.AutoFlush = $true
// $r = [System.IO.StreamReader]::new($s)
// $w.Write("SUBSCRIBE alerts`r`n")
// while ($null -ne ($line = $r.ReadLine())) { Write-Host $line }
// Terminal 3 (Publisher bắn bản tin vào kênh alerts):
// $c = [System.Net.Sockets.TcpClient]::new("127.0.0.1", 16379)
// $s = $c.GetStream()
// $w = [System.IO.StreamWriter]::new($s); $w.AutoFlush = $true
// $r = [System.IO.StreamReader]::new($s)
// $w.Write("PUBLISH alerts robot-battery-low`r`n")
// Write-Host "So nguoi nhan:" $r.ReadLine()
// $c.Close()
// (Terminal 3 nhận :1, còn Terminal 2 lập tức in ra khung RESP2: *3, $7, message, $6, alerts, $17, robot-battery-low.)

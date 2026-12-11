// Sang Bước 3: PUB/SUB Event Bus (PUBLISH & SUBSCRIBE) bằng tokio::sync::broadcast.
// Ở bước này, kv-broker không chỉ lưu trạng thái Key-Value mà còn trở thành đường truyền sự kiện thời gian thực (ví dụ: win-watch bắn cảnh báo vào kênh alerts, hàng loạt Dashboard/Worker đang SUBSCRIBE alerts sẽ nhận được ngay lập tức):
// Quản lý kênh (PubSub): Dùng thêm một DashMap<String, broadcast::Sender<Bytes>> ánh xạ tên kênh sang bộ phát sóng đa người nhận (broadcast).
// PUBLISH <channel> <message>: Đẩy gói Bytes (clone $O(1)$) vào Sender của kênh đó và trả về số lượng Client đang lắng nghe (:N).
// SUBSCRIBE <channel>: Chuyển kết nối TCP của Client sang chế độ lắng nghe (Subscriber Mode) — dùng tokio::select! để vừa nhận tin từ broadcast::Receiver đẩy thẳng ra socket, vừa phát hiện ngay nếu Client ngắt kết nối.

use bytes::{Buf, Bytes, BytesMut};
use dashmap::DashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::broadcast; // [MỚI] Kênh phát sóng 1-nhiều (1 Publisher -> nhiều Subscriber)

const LISTEN_ADDR: &str = "127.0.0.1:16379";

struct Entry {
    value: Bytes,
    expires_at: Option<Instant>,
}

impl Entry {
    fn is_expired(&self) -> bool {
        self.expires_at.map_or(false, |t| Instant::now() >= t)
    }
}

type Db = Arc<DashMap<String, Entry>>;
// [MỚI] Bảng quản lý các kênh Pub/Sub: Key = tên kênh, Value = đầu phát broadcast::Sender
type PubSub = Arc<DashMap<String, broadcast::Sender<Bytes>>>;

// =========================================================================
// KHỐI 1: RESP PARSER & ENCODER (GIỮ NGUYÊN)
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

// [MỚI] Tách hàm trích xuất mảng đối số từ RespValue::Array để dùng chung cho cả SUBSCRIBE và lệnh thường
fn extract_command_parts(frame: RespValue) -> Result<Vec<Bytes>, RespValue> {
    let RespValue::Array(args) = frame else {
        return Err(RespValue::Error("ERR lenh phai la RESP Array".to_string()));
    };
    if args.is_empty() {
        return Err(RespValue::Error("ERR lenh rong".to_string()));
    }

    let mut parts = Vec::with_capacity(args.len());
    for arg in args {
        match arg {
            RespValue::BulkString(b) => parts.push(b),
            RespValue::SimpleString(s) => parts.push(Bytes::from(s)),
            _ => return Err(RespValue::Error("ERR doi so phai la chuoi".to_string())),
        }
    }
    Ok(parts)
}

// =========================================================================
// KHỐI 2 [CẬP NHẬT]: THỰC THI LỆNH (THÊM `PUBLISH`)
// =========================================================================
fn execute_command(parts: &[Bytes], db: &Db, pubsub: &PubSub) -> RespValue {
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
                Some(Instant::now() + Duration::from_secs(secs))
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
            let expired = {
                match db.get(key.as_ref()) {
                    Some(entry) if !entry.is_expired() => {
                        return RespValue::BulkString(entry.value.clone());
                    }
                    Some(_) => true,
                    None => return RespValue::Null,
                }
            };
            if expired {
                db.remove(key.as_ref());
            }
            RespValue::Null
        }
        "EXPIRE" => {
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
                        return RespValue::Integer(1);
                    }
                    Some(_) => true,
                    None => return RespValue::Integer(0),
                }
            };
            if expired {
                db.remove(key.as_ref());
            }
            RespValue::Integer(0)
        }
        "TTL" => {
            if parts.len() != 2 {
                return RespValue::Error("ERR cu phap: TTL <key>".to_string());
            }
            let key = String::from_utf8_lossy(&parts[1]);
            let expired = {
                match db.get(key.as_ref()) {
                    Some(entry) if entry.is_expired() => true,
                    Some(entry) => match entry.expires_at {
                        None => return RespValue::Integer(-1),
                        Some(t) => {
                            let rem = t.saturating_duration_since(Instant::now()).as_secs() as i64;
                            return RespValue::Integer(rem);
                        }
                    },
                    None => return RespValue::Integer(-2),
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
        // [MỚI] Lệnh PUBLISH <channel> <message>: phát tin tới toàn bộ Subscriber của kênh
        "PUBLISH" => {
            if parts.len() != 3 {
                return RespValue::Error("ERR cu phap: PUBLISH <channel> <message>".to_string());
            }
            let channel = String::from_utf8_lossy(&parts[1]);
            let receivers = match pubsub.get(channel.as_ref()) {
                // `tx.send()` trả về số lượng Receiver nhận được tin; trả Err nếu không có ai nghe -> unwrap_or(0)
                Some(tx) => tx.send(parts[2].clone()).unwrap_or(0) as i64,
                None => 0,
            };
            RespValue::Integer(receivers) // Trả về số người nhận theo chuẩn Redis (:N\r\n)
        }
        _ => RespValue::Error(format!("ERR lenh khong ho tro: '{}'", cmd)),
    }
}

// =========================================================================
// KHỐI 3 [MỚI]: VÒNG LẶP SUBSCRIBER MODE (CHUYỂN KẾT NỐI SANG NGHE SỰ KIỆN)
// =========================================================================
async fn run_subscriber_loop(
    stream: &mut TcpStream,
    buf: &mut BytesMut,
    channel: String,
    pubsub: &PubSub,
) {
    // Lấy đầu thu (Receiver) từ kênh hiện có, hoặc tự tạo kênh mới với sức chứa đệm 1024 tin nhắn
    let mut rx = {
        let tx = pubsub
            .entry(channel.clone())
            .or_insert_with(|| broadcast::channel(1024).0);
        tx.subscribe() // Đăng ký 1 Receiver mới và thả khóa DashMap ngay lập tức
    };

    // Gửi gói xác nhận đăng ký chuẩn Redis: ["subscribe", <channel>, 1]
    let ack = RespValue::Array(vec![
        RespValue::BulkString(Bytes::from_static(b"subscribe")),
        RespValue::BulkString(Bytes::from(channel.clone())),
        RespValue::Integer(1),
    ]);
    if stream.write_all(&ack.encode()).await.is_err() {
        return;
    }

    // Chờ đồng thời: có tin nhắn mới phát vào kênh HOẶC Client ngắt kết nối TCP
    loop {
        tokio::select! {
            recv_res = rx.recv() => {
                match recv_res {
                    Ok(payload) => {
                        // Đóng gói tin nhắn chuẩn Redis Pub/Sub: ["message", <channel>, <payload>]
                        let msg = RespValue::Array(vec![
                            RespValue::BulkString(Bytes::from_static(b"message")),
                            RespValue::BulkString(Bytes::from(channel.clone())),
                            RespValue::BulkString(payload),
                        ]);
                        if stream.write_all(&msg.encode()).await.is_err() {
                            return; // Client đứt kết nối khi đang ghi
                        }
                    }
                    // Nếu Subscriber đọc quá chậm bị tràn 1024 tin -> bỏ qua tin cũ và tiếp tục nghe
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => return,
                }
            }
            read_res = stream.read_buf(buf) => {
                match read_res {
                    Ok(0) | Err(_) => return, // Client chủ động đóng kết nối
                    Ok(_) => buf.clear(),     // Bỏ qua dữ liệu thừa trong lúc đang ở chế độ chỉ-nghe
                }
            }
        }
    }
}

// =========================================================================
// KHỐI 4: LUỒNG DỌN RÁC TTL & XỬ LÝ CLIENT
// =========================================================================
async fn run_ttl_janitor(db: Db) {
    let mut ticker = tokio::time::interval(Duration::from_secs(1));
    loop {
        ticker.tick().await;
        db.retain(|_, entry| !entry.is_expired());
    }
}

async fn handle_client(
    mut stream: TcpStream,
    peer: std::net::SocketAddr,
    db: Db,
    pubsub: PubSub, // [MỚI] Truyền bảng Pub/Sub vào từng kết nối
) {
    let mut buf = BytesMut::with_capacity(4096);

    loop {
        loop {
            match parse_resp(&buf) {
                Ok(Some((frame, consumed))) => {
                    buf.advance(consumed);
                    let parts = match extract_command_parts(frame) {
                        Ok(p) => p,
                        Err(err_resp) => {
                            if stream.write_all(&err_resp.encode()).await.is_err() {
                                return;
                            }
                            continue;
                        }
                    };

                    // [MỚI] Nếu Client gửi `SUBSCRIBE <channel>` -> chuyển toàn bộ kết nối sang chế độ nghe
                    if parts[0].eq_ignore_ascii_case(b"SUBSCRIBE") {
                        if parts.len() != 2 {
                            let err = RespValue::Error("ERR cu phap: SUBSCRIBE <channel>".to_string());
                            let _ = stream.write_all(&err.encode()).await;
                            continue;
                        }
                        let channel = String::from_utf8_lossy(&parts[1]).to_string();
                        run_subscriber_loop(&mut stream, &mut buf, channel, &pubsub).await;
                        return; // Khi thoát khỏi Subscriber Mode thì kết thúc phiên
                    }

                    let resp = execute_command(&parts, &db, &pubsub);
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
    let pubsub: PubSub = Arc::new(DashMap::new()); // [MỚI] Khởi tạo bảng Pub/Sub rỗng

    let janitor_db = Arc::clone(&db);
    tokio::spawn(async move {
        run_ttl_janitor(janitor_db).await;
    });

    println!("[kv-broker] Mini Redis (RESP + TTL + PUB/SUB) dang lang nghe tai {}", LISTEN_ADDR);
    println!("[kv-broker] Lenh ho tro: PING | ECHO | SET [EX] | GET | EXPIRE | TTL | DEL | PUBLISH | SUBSCRIBE\n");

    loop {
        let (stream, peer) = listener.accept().await?;
        let db_clone = Arc::clone(&db);
        let ps_clone = Arc::clone(&pubsub); // [MỚI] Chia sẻ bảng Pub/Sub cho task mới
        tokio::spawn(async move {
            handle_client(stream, peer, db_clone, ps_clone).await;
        });
    }
}

// Test thực chiến PUB/SUB trên 3 cửa sổ PowerShell:Cửa sổ 1 (Server):PowerShellcargo run
// Cửa sổ 2 (Subscriber — đứng nghe kênh alerts):PowerShell$tcp = New-Object System.Net.Sockets.TcpClient("127.0.0.1", 16379)
// $s = $tcp.GetStream()
// $w = New-Object System.IO.StreamWriter($s); $w.AutoFlush = $true
// $r = New-Object System.IO.StreamReader($s)

// # Đăng ký nghe kênh `alerts`
// $w.Write("*2`r`n`$9`r`nSUBSCRIBE`r`n`$6`r`nalerts`r`n")
// while ($true) {
//     $line = $r.ReadLine()
//     if ($null -eq $line) { break }
//     Write-Host $line
// }
// Cửa sổ 3 (Publisher — bắn 1 cảnh báo vào kênh alerts):PowerShell$tcp = New-Object System.Net.Sockets.TcpClient("127.0.0.1", 16379)
// $s = $tcp.GetStream()
// $w = New-Object System.IO.StreamWriter($s); $w.AutoFlush = $true
// $r = New-Object System.IO.StreamReader($s)

// $w.Write("*3`r`n`$7`r`nPUBLISH`r`n`$6`r`nalerts`r`n`$24`r`nHIGH: suspicious.ps1 run`r`n")
// "So nguoi nhan: " + $r.ReadLine()
// $tcp.Close()
// Cửa sổ 3 sẽ trả về :1, và Cửa sổ 2 lập tức bật ra mảng message $\rightarrow$ alerts $\rightarrow$ HIGH: suspicious.ps1 run.
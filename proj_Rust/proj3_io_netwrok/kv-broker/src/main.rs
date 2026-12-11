// Bước 3 này đang xây PUB/SUB Event Bus (mô hình Phát thanh – Nghe đài) bên trong kv-broker.

// Tại sao phải mở 3 cửa sổ PowerShell?
// Vì mô hình Pub/Sub luôn có 3 vai trò độc lập chạy song song:

// Cửa sổ 1 — Broker (kv-broker Server): Đóng vai trạm trung chuyển. Nó không tự tạo tin nhắn, chỉ làm nhiệm vụ quản lý các kênh (như kênh alerts) và chuyển tiếp tin ngay lập tức.

// Cửa sổ 2 — Subscriber (Người nghe): Kết nối vào Broker rồi chạy lệnh SUBSCRIBE alerts. Từ lúc đó cửa sổ này bị khóa ở chế độ chỉ đứng chờ nhận tin, không gõ lệnh khác được nữa.

// Cửa sổ 3 — Publisher (Người phát): Phải mở cửa sổ riêng để gửi lệnh PUBLISH alerts "..." lên Broker. Ngay khi cửa sổ 3 bắn tin, Broker lập tức đẩy bản sao sang cửa sổ 2 (và bất kỳ cửa sổ Subscriber nào khác đang nghe cùng kênh alerts).

use bytes::{Buf, Bytes, BytesMut};
use dashmap::DashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::fs::OpenOptions; // [MỚI] Mở file bất đồng bộ để ghi nối đuôi (append) log AOF
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{broadcast, mpsc}; // [MỚI] Thêm mpsc để đẩy lệnh ghi sang luồng AOF chạy nền

const LISTEN_ADDR: &str = "127.0.0.1:16379";
const AOF_PATH: &str = "kv_broker.aof"; // [MỚI] Tên file nhật ký lưu dữ liệu xuống đĩa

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
type PubSub = Arc<DashMap<String, broadcast::Sender<Bytes>>>;
type AofSender = mpsc::UnboundedSender<Vec<u8>>; // [MỚI] Kênh gửi byte RESP sang luồng ghi đĩa AOF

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

// [MỚI] Đóng gói lại mảng đối số lệnh thành byte chuẩn RESP để lưu xuống file AOF
fn encode_command_as_resp(parts: &[Bytes]) -> Vec<u8> {
    let items = parts.iter().cloned().map(RespValue::BulkString).collect();
    RespValue::Array(items).encode()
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
// KHỐI 2 [CẬP NHẬT]: THỰC THI LỆNH & ĐẨY LỆNH GHI SANG AOF
// =========================================================================
fn execute_command(
    parts: &[Bytes],
    db: &Db,
    pubsub: &PubSub,
    aof_tx: Option<&AofSender>, // [MỚI] Some(tx) khi chạy thật, None khi đang replay AOF lúc khởi động
) -> RespValue {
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
            // [MỚI] Ghi lệnh SET vào AOF
            if let Some(tx) = aof_tx {
                let _ = tx.send(encode_command_as_resp(parts));
            }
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
                        // [MỚI] Chỉ ghi AOF khi đặt EXPIRE thành công
                        if let Some(tx) = aof_tx {
                            let _ = tx.send(encode_command_as_resp(parts));
                        }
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
            // [MỚI] Chỉ ghi AOF nếu thực sự có ít nhất 1 key bị xóa
            if deleted > 0 {
                if let Some(tx) = aof_tx {
                    let _ = tx.send(encode_command_as_resp(parts));
                }
            }
            RespValue::Integer(deleted)
        }
        "PUBLISH" => {
            if parts.len() != 3 {
                return RespValue::Error("ERR cu phap: PUBLISH <channel> <message>".to_string());
            }
            let channel = String::from_utf8_lossy(&parts[1]);
            let receivers = match pubsub.get(channel.as_ref()) {
                Some(tx) => tx.send(parts[2].clone()).unwrap_or(0) as i64,
                None => 0,
            };
            RespValue::Integer(receivers)
        }
        _ => RespValue::Error(format!("ERR lenh khong ho tro: '{}'", cmd)),
    }
}

// =========================================================================
// KHỐI 3 [MỚI]: AOF PERSISTENCE — KHÔI PHỤC KHI BẬT & GHI NỀN BẤT ĐỒNG BỘ
// =========================================================================

// [MỚI] Đọc file `kv_broker.aof` khi khởi động và chạy lại toàn bộ lệnh cũ vào RAM
async fn replay_aof(path: &str, db: &Db, pubsub: &PubSub) -> tokio::io::Result<usize> {
    let data = match tokio::fs::read(path).await {
        Ok(d) => d,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(0), // Chưa có file AOF -> bỏ qua
        Err(e) => return Err(e),
    };

    let mut pos = 0;
    let mut count = 0;
    while pos < data.len() {
        match parse_resp(&data[pos..]) {
            Ok(Some((frame, consumed))) => {
                pos += consumed;
                if let Ok(parts) = extract_command_parts(frame) {
                    execute_command(&parts, db, pubsub, None); // Truyền None để không ghi lặp lại vào AOF
                    count += 1;
                }
            }
            _ => break, // Dừng an toàn nếu dòng cuối bị cắt dở do mất điện đột ngột
        }
    }
    Ok(count)
}

// [MỚI] Luồng nền nhận các gói lệnh RESP từ kênh `mpsc` và ghi nối đuôi xuống đĩa
async fn run_aof_writer(path: String, mut rx: mpsc::UnboundedReceiver<Vec<u8>>) {
    let mut file = match OpenOptions::new().create(true).append(true).open(&path).await {
        Ok(f) => f,
        Err(e) => {
            eprintln!("[AOF] Khong mo duoc file '{}': {}", path, e);
            return;
        }
    };

    while let Some(raw_cmd) = rx.recv().await {
        if let Err(e) = file.write_all(&raw_cmd).await {
            eprintln!("[AOF] Loi ghi file: {}", e);
            continue;
        }
        let _ = file.flush().await; // Đẩy dữ liệu từ buffer xuống hệ điều hành ngay lập tức
    }
}

// =========================================================================
// KHỐI 4: SUBSCRIBER MODE, TTL JANITOR & XỬ LÝ CLIENT
// =========================================================================
async fn run_subscriber_loop(
    stream: &mut TcpStream,
    buf: &mut BytesMut,
    channel: String,
    pubsub: &PubSub,
) {
    let mut rx = {
        let tx = pubsub
            .entry(channel.clone())
            .or_insert_with(|| broadcast::channel(1024).0);
        tx.subscribe()
    };

    let ack = RespValue::Array(vec![
        RespValue::BulkString(Bytes::from_static(b"subscribe")),
        RespValue::BulkString(Bytes::from(channel.clone())),
        RespValue::Integer(1),
    ]);
    if stream.write_all(&ack.encode()).await.is_err() {
        return;
    }

    loop {
        tokio::select! {
            recv_res = rx.recv() => {
                match recv_res {
                    Ok(payload) => {
                        let msg = RespValue::Array(vec![
                            RespValue::BulkString(Bytes::from_static(b"message")),
                            RespValue::BulkString(Bytes::from(channel.clone())),
                            RespValue::BulkString(payload),
                        ]);
                        if stream.write_all(&msg.encode()).await.is_err() {
                            return;
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => return,
                }
            }
            read_res = stream.read_buf(buf) => {
                match read_res {
                    Ok(0) | Err(_) => return,
                    Ok(_) => buf.clear(),
                }
            }
        }
    }
}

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
    pubsub: PubSub,
    aof_tx: AofSender, // [MỚI] Truyền đầu gửi AOF vào từng kết nối Client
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

                    if parts[0].eq_ignore_ascii_case(b"SUBSCRIBE") {
                        if parts.len() != 2 {
                            let err = RespValue::Error("ERR cu phap: SUBSCRIBE <channel>".to_string());
                            let _ = stream.write_all(&err.encode()).await;
                            continue;
                        }
                        let channel = String::from_utf8_lossy(&parts[1]).to_string();
                        run_subscriber_loop(&mut stream, &mut buf, channel, &pubsub).await;
                        return;
                    }

                    let resp = execute_command(&parts, &db, &pubsub, Some(&aof_tx));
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
    let db: Db = Arc::new(DashMap::new());
    let pubsub: PubSub = Arc::new(DashMap::new());

    // [MỚI] Bước 1: Khôi phục dữ liệu từ file AOF trước khi mở cổng đón Client
    let replayed = replay_aof(AOF_PATH, &db, &pubsub).await?;
    println!("[kv-broker] Da khoi phuc {} lenh tu '{}'", replayed, AOF_PATH);

    // [MỚI] Bước 2: Khởi chạy luồng nền ghi AOF bất đồng bộ
    let (aof_tx, aof_rx) = mpsc::unbounded_channel::<Vec<u8>>();
    tokio::spawn(async move {
        run_aof_writer(AOF_PATH.to_string(), aof_rx).await;
    });

    let janitor_db = Arc::clone(&db);
    tokio::spawn(async move {
        run_ttl_janitor(janitor_db).await;
    });

    let listener = TcpListener::bind(LISTEN_ADDR).await?;
    println!("[kv-broker] Mini Redis (RESP + TTL + PUB/SUB + AOF) dang lang nghe tai {}\n", LISTEN_ADDR);

    loop {
        let (stream, peer) = listener.accept().await?;
        let db_clone = Arc::clone(&db);
        let ps_clone = Arc::clone(&pubsub);
        let aof_clone = aof_tx.clone(); // [MỚI] Nhân bản đầu gửi mpsc cho từng Client
        tokio::spawn(async move {
            handle_client(stream, peer, db_clone, ps_clone, aof_clone).await;
        });
    }
}


// Test kiểm chứng AOF Persistence (Tắt Server bật lại không mất dữ liệu):
// Cửa sổ 1: Chạy cargo run (lần đầu sẽ báo Da khoi phuc 0 lenh tu 'kv_broker.aof').

// Cửa sổ 2: Ghi 1 key vào kv-broker:

// PowerShell


// $tcp = New-Object System.Net.Sockets.TcpClient("127.0.0.1", 16379)
// $s = $tcp.GetStream()
// $w = New-Object System.IO.StreamWriter($s); $w.AutoFlush = $true
// $r = New-Object System.IO.StreamReader($s)

// $w.Write("*3`r`n`$3`r`nSET`r`n`$6`r`nconfig`r`n`$11`r`nproduction1`r`n")
// "SET: " + $r.ReadLine()
// $tcp.Close()
// Quay lại Cửa sổ 1: Bấm Ctrl+C tắt hẳn Server, rồi chạy lại cargo run. Bạn sẽ thấy dòng:[kv-broker] Da khoi phuc 1 lenh tu 'kv_broker.aof'

// Cửa sổ 2: Đọc lại key config vừa lưu trước khi tắt Server:

// PowerShell


// $tcp = New-Object System.Net.Sockets.TcpClient("127.0.0.1", 16379)
// $s = $tcp.GetStream()
// $w = New-Object System.IO.StreamWriter($s); $w.AutoFlush = $true
// $r = New-Object System.IO.StreamReader($s)

// $w.Write("*2`r`n`$3`r`nGET`r`n`$6`r`nconfig`r`n")
// 1..2 | ForEach-Object { $r.ReadLine() }
// $tcp.Close()
// Trả về $11 và production1 là AOF hoạt động hoàn chỉnh!

// Hoàn thành xong kv-broker, bạn đã đi trọn 2/4 project tầng Networking (rust-hub và kv-broker). Test xong báo mình để sang Project 3: quic-beam (P2P File Transfer siêu tốc qua QUIC + blake3 + Resume) nhé!

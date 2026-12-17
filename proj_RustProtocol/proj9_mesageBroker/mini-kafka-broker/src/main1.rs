use bytes::{Buf, BufMut, BytesMut}; // Đọc/ghi các kiểu i16/i32/i64 Big-Endian theo chuẩn Kafka
use std::collections::HashMap; // Quản lý danh sách topic và bộ đếm offset hiện tại
use std::env; // Đọc tham số dòng lệnh (server / versions / produce / fetch)
use std::error::Error; // Kiểu lỗi tổng quát Box<dyn Error>
use std::fs::{self, File, OpenOptions}; // Lưu trữ Append-Only Log bền vững trên đĩa
use std::io::{Read, Seek, SeekFrom, Write}; // Đọc/ghi tuần tự file log
use std::net::SocketAddr; // Địa chỉ TCP lắng nghe (mặc định 127.0.0.1:9092)
use std::path::PathBuf; // Đường dẫn thư mục chứa file .log
use std::sync::Arc; // Chia sẻ trạng thái Broker giữa các kết nối TCP
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Mutex; // Đồng bộ hóa thao tác ghi Append-Only Log

// Mã ApiKey chuẩn của giao thức Apache Kafka
const API_PRODUCE: i16 = 0;
const API_FETCH: i16 = 1;
const API_METADATA: i16 = 3;
const API_VERSIONS: i16 = 18;

const DATA_DIR: &str = "kafka_data"; // Thư mục lưu các file Append-Only Log

// =========================================================================
// 1. APPEND-ONLY LOG ENGINE TRÊN ĐĨA
// Định dạng mỗi bản ghi trên đĩa: [offset: i64 BE][payload_len: u32 BE][payload bytes]
// =========================================================================
struct TopicLog {
    path: PathBuf,
    next_offset: i64,
}

impl TopicLog {
    // Mở hoặc tạo mới file log cho 1 topic và quét để khôi phục next_offset
    fn open(dir: &str, topic: &str) -> Result<Self, Box<dyn Error + Send + Sync>> {
        fs::create_dir_all(dir)?;
        let path = PathBuf::from(dir).join(format!("{topic}.log"));
        let mut next_offset = 0_i64;

        if path.exists() {
            let mut f = File::open(&path)?;
            let mut hdr = [0u8; 12]; // 8B offset + 4B len
            while f.read_exact(&mut hdr).is_ok() {
                let offset = i64::from_be_bytes(hdr[0..8].try_into().unwrap());
                let len = u32::from_be_bytes(hdr[8..12].try_into().unwrap()) as i64;
                f.seek(SeekFrom::Current(len))?;
                next_offset = offset + 1;
            }
        }

        Ok(Self { path, next_offset })
    }

    // Ghi nối tiếp (append) 1 bản ghi vào cuối file và trả về offset vừa cấp
    fn append(&mut self, payload: &[u8]) -> Result<i64, Box<dyn Error + Send + Sync>> {
        let mut f = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)?;
        let offset = self.next_offset;
        f.write_all(&offset.to_be_bytes())?;
        f.write_all(&(payload.len() as u32).to_be_bytes())?;
        f.write_all(payload)?;
        f.flush()?;
        self.next_offset += 1;
        Ok(offset)
    }

    // Đọc tối đa `max_records` bản ghi bắt đầu từ `from_offset`
    fn fetch(
        &self,
        from_offset: i64,
        max_records: usize,
    ) -> Result<Vec<(i64, Vec<u8>)>, Box<dyn Error + Send + Sync>> {
        let mut out = Vec::new();
        if !self.path.exists() {
            return Ok(out);
        }

        let mut f = File::open(&self.path)?;
        let mut hdr = [0u8; 12];
        while out.len() < max_records && f.read_exact(&mut hdr).is_ok() {
            let offset = i64::from_be_bytes(hdr[0..8].try_into().unwrap());
            let len = u32::from_be_bytes(hdr[8..12].try_into().unwrap()) as usize;
            if offset >= from_offset {
                let mut payload = vec![0u8; len];
                f.read_exact(&mut payload)?;
                out.push((offset, payload));
            } else {
                f.seek(SeekFrom::Current(len as i64))?;
            }
        }
        Ok(out)
    }
}

struct BrokerStorage {
    topics: HashMap<String, TopicLog>,
}

impl BrokerStorage {
    fn new() -> Self {
        Self {
            topics: HashMap::new(),
        }
    }

    fn get_or_open(&mut self, topic: &str) -> Result<&mut TopicLog, Box<dyn Error + Send + Sync>> {
        if !self.topics.contains_key(topic) {
            let log = TopicLog::open(DATA_DIR, topic)?;
            self.topics.insert(topic.to_string(), log);
        }
        Ok(self.topics.get_mut(topic).unwrap())
    }
}

// =========================================================================
// CÁC HÀM TIỆN ÍCH ĐỌC/GHI CHUỖI CHUẨN KAFKA ([len: i16 BE][utf8 bytes])
// =========================================================================
fn put_kafka_string(buf: &mut BytesMut, s: &str) {
    buf.put_i16(s.len() as i16);
    buf.put_slice(s.as_bytes());
}

fn read_kafka_string(cur: &mut &[u8]) -> Result<String, String> {
    if cur.remaining() < 2 {
        return Err("Thieu do dai chuoi Kafka".to_string());
    }
    let len = cur.get_i16();
    if len < 0 {
        return Ok(String::new()); // Nullable string (-1)
    }
    let len = len as usize;
    if cur.remaining() < len {
        return Err("Chuoi Kafka bi cat cut".to_string());
    }
    let s = String::from_utf8_lossy(&cur[..len]).to_string();
    cur.advance(len);
    Ok(s)
}

// =========================================================================
// 2. MINI KAFKA BROKER (Xử lý khung nhị phân chuẩn Kafka trên TCP 9092)
// =========================================================================
async fn handle_kafka_client(
    mut stream: TcpStream,
    storage: Arc<Mutex<BrokerStorage>>,
    broker_addr: SocketAddr,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let peer = stream.peer_addr()?;
    println!("[KAFKA BROKER] Client ket noi tu {peer}");

    loop {
        // Mọi gói Kafka Request đều bắt đầu bằng 4 byte độ dài (MessageSize: i32 BE)
        let msg_size = match stream.read_i32().await {
            Ok(sz) if sz >= 8 && sz <= 10_000_000 => sz as usize,
            Ok(_) => break,
            Err(_) => break,
        };

        let mut frame = vec![0u8; msg_size];
        stream.read_exact(&mut frame).await?;
        let mut cur = &frame[..];

        // Request Header chuẩn Kafka: [api_key: i16][api_version: i16][correlation_id: i32][client_id: string]
        let api_key = cur.get_i16();
        let api_version = cur.get_i16();
        let correlation_id = cur.get_i32();
        let client_id = read_kafka_string(&mut cur)?;

        println!(
            "[REQ <- {peer}] api_key={api_key} v{api_version} | corr_id={correlation_id} | client='{client_id}'"
        );

        let mut resp_body = BytesMut::new();
        resp_body.put_i32(correlation_id); // Response Header luôn bắt đầu bằng correlation_id

        match api_key {
            // ApiVersions (18): khai báo các API mà Broker hỗ trợ
            API_VERSIONS => {
                resp_body.put_i16(0); // error_code = 0 (NONE)
                let apis = [
                    (API_PRODUCE, 0_i16, 0_i16),
                    (API_FETCH, 0, 0),
                    (API_METADATA, 0, 0),
                    (API_VERSIONS, 0, 0),
                ];
                resp_body.put_i32(apis.len() as i32);
                for (key, min_v, max_v) in apis {
                    resp_body.put_i16(key);
                    resp_body.put_i16(min_v);
                    resp_body.put_i16(max_v);
                }
            }

            // Metadata (3): trả về danh sách Broker và các Topic đang có
            API_METADATA => {
                let topics: Vec<String> = storage.lock().await.topics.keys().cloned().collect();
                // Brokers array (1 broker duy nhất)
                resp_body.put_i32(1);
                resp_body.put_i32(1); // node_id = 1
                put_kafka_string(&mut resp_body, &broker_addr.ip().to_string());
                resp_body.put_i32(broker_addr.port() as i32);

                // Topics array
                resp_body.put_i32(topics.len() as i32);
                for t in topics {
                    resp_body.put_i16(0); // error_code
                    put_kafka_string(&mut resp_body, &t);
                    resp_body.put_i32(1); // 1 partition (id=0)
                    resp_body.put_i16(0); // partition error_code
                    resp_body.put_i32(0); // partition_id = 0
                    resp_body.put_i32(1); // leader = node 1
                }
            }

            // Produce (0): ghi bản ghi vào Append-Only Log của Topic và trả về base_offset
            API_PRODUCE => {
                let topic = read_kafka_string(&mut cur)?;
                let payload_len = cur.get_i32() as usize;
                let payload = &cur[..payload_len.min(cur.remaining())];

                let offset = {
                    let mut st = storage.lock().await;
                    st.get_or_open(&topic)?.append(payload)?
                };
                println!("[PRODUCE] topic='{topic}' | offset={offset} | {} B", payload.len());

                resp_body.put_i16(0); // error_code = 0
                put_kafka_string(&mut resp_body, &topic);
                resp_body.put_i64(offset);
            }

            // Fetch (1): đọc các bản ghi từ `from_offset` trong Append-Only Log
            API_FETCH => {
                let topic = read_kafka_string(&mut cur)?;
                let from_offset = cur.get_i64();
                let max_records = cur.get_i32().max(1) as usize;

                let records = {
                    let mut st = storage.lock().await;
                    st.get_or_open(&topic)?.fetch(from_offset, max_records)?
                };
                println!(
                    "[FETCH  ] topic='{topic}' | from_offset={from_offset} -> {} records",
                    records.len()
                );

                resp_body.put_i16(0); // error_code = 0
                resp_body.put_i32(records.len() as i32);
                for (off, data) in records {
                    resp_body.put_i64(off);
                    resp_body.put_i32(data.len() as i32);
                    resp_body.put_slice(&data);
                }
            }

            _ => {
                resp_body.put_i16(35); // UNSUPPORTED_VERSION / UNKNOWN_API
            }
        }

        // Đóng khung phản hồi: [4-byte total len][resp_body]
        let mut out = BytesMut::with_capacity(4 + resp_body.len());
        out.put_i32(resp_body.len() as i32);
        out.put_slice(&resp_body);
        stream.write_all(&out).await?;
        stream.flush().await?;
    }

    println!("[KAFKA BROKER] Client {peer} da ngat ket noi.");
    Ok(())
}

async fn run_server(addr: SocketAddr) -> Result<(), Box<dyn Error>> {
    let listener = TcpListener::bind(addr).await?;
    let storage = Arc::new(Mutex::new(BrokerStorage::new()));
    println!("[MINI-KAFKA BROKER] Dang lang nghe tai {addr} (Log dir: ./{DATA_DIR})\n");

    loop {
        let (stream, _) = listener.accept().await?;
        let st_ref = Arc::clone(&storage);
        tokio::spawn(async move {
            if let Err(e) = handle_kafka_client(stream, st_ref, addr).await {
                eprintln!("[KAFKA ERR] {e}");
            }
        });
    }
}

// =========================================================================
// 3. CLI TEST TÍCH HỢP (Gửi trực tiếp khung nhị phân Kafka)
// =========================================================================
async fn send_kafka_request(
    addr: SocketAddr,
    api_key: i16,
    body: &[u8],
) -> Result<Vec<u8>, Box<dyn Error>> {
    let mut stream = TcpStream::connect(addr).await?;
    let mut req = BytesMut::new();
    req.put_i16(api_key);
    req.put_i16(0); // api_version = 0
    req.put_i32(101); // correlation_id = 101
    put_kafka_string(&mut req, "rust-kafka-cli");
    req.put_slice(body);

    let mut frame = BytesMut::with_capacity(4 + req.len());
    frame.put_i32(req.len() as i32);
    frame.put_slice(&req);
    stream.write_all(&frame).await?;

    let resp_len = stream.read_i32().await? as usize;
    let mut resp = vec![0u8; resp_len];
    stream.read_exact(&mut resp).await?;
    Ok(resp)
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = env::args().skip(1).collect();
    let mode = args.first().map(String::as_str).unwrap_or("server");
    let addr: SocketAddr = "127.0.0.1:9092".parse()?;

    match mode {
        "server" => {
            let bind: SocketAddr = args
                .get(1)
                .map(String::as_str)
                .unwrap_or("127.0.0.1:9092")
                .parse()?;
            run_server(bind).await?;
        }
        "versions" => {
            let resp = send_kafka_request(addr, API_VERSIONS, &[]).await?;
            let mut cur = &resp[..];
            let corr = cur.get_i32();
            let err = cur.get_i16();
            let count = cur.get_i32();
            println!("[API VERSIONS] corr_id={corr} | err={err} | ho tro {count} API:");
            for _ in 0..count {
                let k = cur.get_i16();
                let min_v = cur.get_i16();
                let max_v = cur.get_i16();
                println!("  - ApiKey={k:2} (v{min_v}..v{max_v})");
            }
        }
        "produce" => {
            let topic = args.get(1).map(String::as_str).unwrap_or("sensor-events");
            let msg = args.get(2).map(String::as_str).unwrap_or("hello kafka log");
            let mut body = BytesMut::new();
            put_kafka_string(&mut body, topic);
            body.put_i32(msg.len() as i32);
            body.put_slice(msg.as_bytes());

            let resp = send_kafka_request(addr, API_PRODUCE, &body).await?;
            let mut cur = &resp[..];
            let _corr = cur.get_i32();
            let err = cur.get_i16();
            let resp_topic = read_kafka_string(&mut cur)?;
            let offset = cur.get_i64();
            println!("[PRODUCE OK] topic='{resp_topic}' | offset={offset} | err={err}");
        }
        "fetch" => {
            let topic = args.get(1).map(String::as_str).unwrap_or("sensor-events");
            let from_offset: i64 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(0);
            let mut body = BytesMut::new();
            put_kafka_string(&mut body, topic);
            body.put_i64(from_offset);
            body.put_i32(10); // tối đa 10 bản ghi

            let resp = send_kafka_request(addr, API_FETCH, &body).await?;
            let mut cur = &resp[..];
            let _corr = cur.get_i32();
            let err = cur.get_i16();
            let count = cur.get_i32();
            println!("[FETCH <- '{topic}' tu offset {from_offset}] err={err} | {count} ban ghi:");
            for _ in 0..count {
                let off = cur.get_i64();
                let len = cur.get_i32() as usize;
                let data = String::from_utf8_lossy(&cur[..len]).to_string();
                cur.advance(len);
                println!("  [offset={off}] {data}");
            }
        }
        _ => {
            println!("Cach dung:");
            println!("  1) Broker   : cargo run -- server [127.0.0.1:9092]");
            println!("  2) Versions : cargo run -- versions");
            println!("  3) Produce  : cargo run -- produce <topic> \"<noi_dung>\"");
            println!("  4) Fetch    : cargo run -- fetch <topic> [from_offset]");
        }
    }

    Ok(())
}

// 4. Chạy và kiểm tra trên 2 cửa sổ PowerShell
// Terminal 1 (Khởi động Mini Kafka Broker trên cổng 9092):
// cargo run -- server
// Terminal 2 (Kiểm tra ApiVersions, ghi log bằng Produce và đọc lại bằng Fetch):
// # 1. Hỏi danh sách API Broker hỗ trợ
// cargo run -- versions

// # 2. Ghi 3 sự kiện vào Append-Only Log (lưu thật vào ./kafka_data/sensor-events.log)
// cargo run -- produce sensor-events "temp=27.5C"
// cargo run -- produce sensor-events "temp=28.1C"
// cargo run -- produce sensor-events "temp=29.0C"

// # 3. Đọc lại từ offset 0 hoặc từ offset 1
// cargo run -- fetch sensor-events 0
// cargo run -- fetch sensor-events 1
// (Thử tắt Terminal 1 bằng Ctrl + C rồi bật lại cargo run -- server và chạy fetch — dữ liệu vẫn còn nguyên vì đã ghi bền vững xuống file Append-Only Log trên đĩa!)

// Sang Bước 2 (bước cuối của mini-kafka-broker & Nhóm 9): bổ sung Consumer Group Offsets (OffsetCommit = ApiKey 8 và OffsetFetch = ApiKey 9) lưu bền vững xuống đĩa (./kafka_data/offsets.db), kèm lệnh CLI consume <group> <topic> tự động đọc tiếp từ vị trí đã lưu và commit offset mới.

use bytes::{Buf, BufMut, BytesMut};
use std::collections::HashMap;
use std::env;
use std::error::Error;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Mutex;

const API_PRODUCE: i16 = 0;
const API_FETCH: i16 = 1;
const API_METADATA: i16 = 3;
const API_OFFSET_COMMIT: i16 = 8; // [M] Lưu vị trí đã đọc (offset) của 1 Consumer Group
const API_OFFSET_FETCH: i16 = 9;  // [M] Lấy vị trí đã đọc gần nhất của 1 Consumer Group
const API_VERSIONS: i16 = 18;

const DATA_DIR: &str = "kafka_data";
const OFFSETS_FILE: &str = "offsets.db"; // [M] File lưu bảng tiến độ Consumer Group trên đĩa

// =========================================================================
// 1. APPEND-ONLY LOG & CONSUMER OFFSET STORAGE TRÊN ĐĨA
// =========================================================================
struct TopicLog {
    path: PathBuf,
    next_offset: i64,
}

impl TopicLog {
    fn open(dir: &str, topic: &str) -> Result<Self, Box<dyn Error + Send + Sync>> {
        fs::create_dir_all(dir)?;
        let path = PathBuf::from(dir).join(format!("{topic}.log"));
        let mut next_offset = 0_i64;

        if path.exists() {
            let mut f = File::open(&path)?;
            let mut hdr = [0u8; 12];
            while f.read_exact(&mut hdr).is_ok() {
                let offset = i64::from_be_bytes(hdr[0..8].try_into().unwrap());
                let len = u32::from_be_bytes(hdr[8..12].try_into().unwrap()) as i64;
                f.seek(SeekFrom::Current(len))?;
                next_offset = offset + 1;
            }
        }

        Ok(Self { path, next_offset })
    }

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
    offsets: HashMap<(String, String), i64>, // [M] Key = (group_id, topic) -> next_offset
    offsets_path: PathBuf,                   // [M] Đường dẫn tới ./kafka_data/offsets.db
}

impl BrokerStorage {
    fn new() -> Self {
        let _ = fs::create_dir_all(DATA_DIR);
        let offsets_path = PathBuf::from(DATA_DIR).join(OFFSETS_FILE); // [M]
        let mut offsets = HashMap::new(); // [M]

        // [M] Khôi phục bảng Consumer Group Offsets từ đĩa khi Broker khởi động
        if let Ok(content) = fs::read_to_string(&offsets_path) {
            for line in content.lines() {
                let parts: Vec<&str> = line.split('|').collect();
                if parts.len() == 3 {
                    if let Ok(off) = parts[2].parse::<i64>() {
                        offsets.insert((parts[0].to_string(), parts[1].to_string()), off);
                    }
                }
            }
        }

        Self {
            topics: HashMap::new(),
            offsets,      // [M]
            offsets_path, // [M]
        }
    }

    fn get_or_open(&mut self, topic: &str) -> Result<&mut TopicLog, Box<dyn Error + Send + Sync>> {
        if !self.topics.contains_key(topic) {
            let log = TopicLog::open(DATA_DIR, topic)?;
            self.topics.insert(topic.to_string(), log);
        }
        Ok(self.topics.get_mut(topic).unwrap())
    }

    // [M] Ghi nhận và lưu bền vững offset mới của (group, topic) xuống đĩa
    fn commit_offset(
        &mut self,
        group: &str,
        topic: &str,
        offset: i64,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        self.offsets
            .insert((group.to_string(), topic.to_string()), offset);
        let mut dump = String::new();
        for ((g, t), off) in &self.offsets {
            dump.push_str(&format!("{g}|{t}|{off}\n"));
        }
        fs::write(&self.offsets_path, dump)?;
        Ok(())
    }

    // [M] Trả về offset đã commit gần nhất của (group, topic); mặc định 0 nếu chưa từng đọc
    fn fetch_offset(&self, group: &str, topic: &str) -> i64 {
        *self
            .offsets
            .get(&(group.to_string(), topic.to_string()))
            .unwrap_or(&0)
    }
}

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
        return Ok(String::new());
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
// 2. MINI KAFKA BROKER (Hỗ trợ Produce / Fetch / Metadata / OffsetCommit / OffsetFetch)
// =========================================================================
async fn handle_kafka_client(
    mut stream: TcpStream,
    storage: Arc<Mutex<BrokerStorage>>,
    broker_addr: SocketAddr,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let peer = stream.peer_addr()?;
    println!("[KAFKA BROKER] Client ket noi tu {peer}");

    loop {
        let msg_size = match stream.read_i32().await {
            Ok(sz) if sz >= 8 && sz <= 10_000_000 => sz as usize,
            Ok(_) => break,
            Err(_) => break,
        };

        let mut frame = vec![0u8; msg_size];
        stream.read_exact(&mut frame).await?;
        let mut cur = &frame[..];

        let api_key = cur.get_i16();
        let api_version = cur.get_i16();
        let correlation_id = cur.get_i32();
        let client_id = read_kafka_string(&mut cur)?;

        println!(
            "[REQ <- {peer}] api_key={api_key} v{api_version} | corr_id={correlation_id} | client='{client_id}'"
        );

        let mut resp_body = BytesMut::new();
        resp_body.put_i32(correlation_id);

        match api_key {
            API_VERSIONS => {
                resp_body.put_i16(0);
                let apis = [
                    (API_PRODUCE, 0_i16, 0_i16),
                    (API_FETCH, 0, 0),
                    (API_METADATA, 0, 0),
                    (API_OFFSET_COMMIT, 0, 0), // [M]
                    (API_OFFSET_FETCH, 0, 0),  // [M]
                    (API_VERSIONS, 0, 0),
                ];
                resp_body.put_i32(apis.len() as i32);
                for (key, min_v, max_v) in apis {
                    resp_body.put_i16(key);
                    resp_body.put_i16(min_v);
                    resp_body.put_i16(max_v);
                }
            }

            API_METADATA => {
                let topics: Vec<String> = storage.lock().await.topics.keys().cloned().collect();
                resp_body.put_i32(1);
                resp_body.put_i32(1);
                put_kafka_string(&mut resp_body, &broker_addr.ip().to_string());
                resp_body.put_i32(broker_addr.port() as i32);

                resp_body.put_i32(topics.len() as i32);
                for t in topics {
                    resp_body.put_i16(0);
                    put_kafka_string(&mut resp_body, &t);
                    resp_body.put_i32(1);
                    resp_body.put_i16(0);
                    resp_body.put_i32(0);
                    resp_body.put_i32(1);
                }
            }

            API_PRODUCE => {
                let topic = read_kafka_string(&mut cur)?;
                let payload_len = cur.get_i32() as usize;
                let payload = &cur[..payload_len.min(cur.remaining())];

                let offset = {
                    let mut st = storage.lock().await;
                    st.get_or_open(&topic)?.append(payload)?
                };
                println!("[PRODUCE] topic='{topic}' | offset={offset} | {} B", payload.len());

                resp_body.put_i16(0);
                put_kafka_string(&mut resp_body, &topic);
                resp_body.put_i64(offset);
            }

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

                resp_body.put_i16(0);
                resp_body.put_i32(records.len() as i32);
                for (off, data) in records {
                    resp_body.put_i64(off);
                    resp_body.put_i32(data.len() as i32);
                    resp_body.put_slice(&data);
                }
            }

            // [M] OffsetCommit (8): lưu tiến độ đọc của Consumer Group xuống đĩa
            API_OFFSET_COMMIT => {
                let group = read_kafka_string(&mut cur)?;
                let topic = read_kafka_string(&mut cur)?;
                let offset = cur.get_i64();
                {
                    let mut st = storage.lock().await;
                    st.commit_offset(&group, &topic, offset)?;
                }
                println!("[COMMIT ] group='{group}' | topic='{topic}' | next_offset={offset}");
                resp_body.put_i16(0); // error_code = 0
            }

            // [M] OffsetFetch (9): truy vấn tiến độ đọc gần nhất của Consumer Group
            API_OFFSET_FETCH => {
                let group = read_kafka_string(&mut cur)?;
                let topic = read_kafka_string(&mut cur)?;
                let offset = storage.lock().await.fetch_offset(&group, &topic);
                println!("[OFF-GET] group='{group}' | topic='{topic}' -> offset={offset}");
                resp_body.put_i16(0); // error_code = 0
                resp_body.put_i64(offset);
            }

            _ => {
                resp_body.put_i16(35);
            }
        }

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
    println!("[MINI-KAFKA BROKER] Dang lang nghe tai {addr} (Log & Offsets: ./{DATA_DIR})\n");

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
// 3. CLI TEST TÍCH HỢP (Thêm lệnh `consume <group> <topic>`)
// =========================================================================
async fn send_kafka_request(
    addr: SocketAddr,
    api_key: i16,
    body: &[u8],
) -> Result<Vec<u8>, Box<dyn Error>> {
    let mut stream = TcpStream::connect(addr).await?;
    let mut req = BytesMut::new();
    req.put_i16(api_key);
    req.put_i16(0);
    req.put_i32(101);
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
            body.put_i32(10);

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
        // [M] Consumer Group hoàn chỉnh: OffsetFetch -> Fetch -> tự động OffsetCommit
        "consume" => {
            let group = args.get(1).map(String::as_str).unwrap_or("analytics-group");
            let topic = args.get(2).map(String::as_str).unwrap_or("sensor-events");

            // Bước 1: Hỏi Broker xem group này đã đọc tới offset nào
            let mut off_req = BytesMut::new();
            put_kafka_string(&mut off_req, group);
            put_kafka_string(&mut off_req, topic);
            let off_resp = send_kafka_request(addr, API_OFFSET_FETCH, &off_req).await?;
            let mut cur = &off_resp[..];
            let _corr = cur.get_i32();
            let _err = cur.get_i16();
            let current_offset = cur.get_i64();

            // Bước 2: Fetch các bản ghi mới từ current_offset
            let mut fetch_req = BytesMut::new();
            put_kafka_string(&mut fetch_req, topic);
            fetch_req.put_i64(current_offset);
            fetch_req.put_i32(10);
            let fetch_resp = send_kafka_request(addr, API_FETCH, &fetch_req).await?;
            let mut fcur = &fetch_resp[..];
            let _corr = fcur.get_i32();
            let _err = fcur.get_i16();
            let count = fcur.get_i32();

            println!("[CONSUME | group='{group}' | topic='{topic}'] bat dau tu offset={current_offset} ({count} ban ghi moi):");
            let mut next_offset = current_offset;
            for _ in 0..count {
                let off = fcur.get_i64();
                let len = fcur.get_i32() as usize;
                let data = String::from_utf8_lossy(&fcur[..len]).to_string();
                fcur.advance(len);
                println!("  [offset={off}] {data}");
                next_offset = off + 1;
            }

            // Bước 3: Nếu có bản ghi mới -> Commit next_offset lên Broker
            if count > 0 {
                let mut commit_req = BytesMut::new();
                put_kafka_string(&mut commit_req, group);
                put_kafka_string(&mut commit_req, topic);
                commit_req.put_i64(next_offset);
                let _ = send_kafka_request(addr, API_OFFSET_COMMIT, &commit_req).await?;
                println!("[COMMIT OK] Da luu next_offset={next_offset} cho group='{group}'.");
            }
        }
        _ => {
            println!("Cach dung:");
            println!("  1) Broker   : cargo run -- server [127.0.0.1:9092]");
            println!("  2) Versions : cargo run -- versions");
            println!("  3) Produce  : cargo run -- produce <topic> \"<noi_dung>\"");
            println!("  4) Fetch    : cargo run -- fetch <topic> [from_offset]");
            println!("  5) Consume  : cargo run -- consume <group> <topic>"); // [M]
        }
    }

    Ok(())
}


// 2. Chạy và kiểm chứng Consumer Group Offsets
// Terminal 1 (Chạy Mini Kafka Broker):
// cargo run -- server
// Terminal 2 (Thử đọc theo từng Consumer Group độc lập):
// # 1. Group 'group-a' đọc lần đầu -> lấy hết bản ghi cũ và tự commit offset mới
// cargo run -- consume group-a sensor-events

// # 2. Group 'group-a' đọc lại ngay -> 0 bản ghi mới (vì đã commit)
// cargo run -- consume group-a sensor-events

// # 3. Ghi thêm 1 sự kiện mới -> 'group-a' chỉ nhận đúng 1 bản ghi mới nhất đó!
// cargo run -- produce sensor-events "temp=30.2C"
// cargo run -- consume group-a sensor-events

// # 4. Group 'group-b' (nhóm khác) đọc cùng topic -> vẫn đọc lại trọn vẹn từ offset 0
// cargo run -- consume group-b sensor-events

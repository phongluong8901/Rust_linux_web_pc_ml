// Sang Bước 2 của mini-mqtt-broker: bổ sung Topic Wildcard (+, #) chuẩn MQTT v3.1.1 và Retained Message (lưu bản tin cuối cùng khi cờ RETAIN = 1 để đẩy ngay lập tức cho thiết bị/Subscriber kết nối vào sau).

use bytes::{Buf, BufMut, Bytes, BytesMut};
use std::collections::{HashMap, HashSet}; // [M] Thêm HashSet để tránh gửi trùng bản tin nếu 1 client khớp nhiều wildcard
use std::env;
use std::error::Error;
use std::io;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::tcp::OwnedReadHalf;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, RwLock};

const PKT_CONNECT: u8 = 1;
const PKT_CONNACK: u8 = 2;
const PKT_PUBLISH: u8 = 3;
const PKT_PUBACK: u8 = 4;
const PKT_SUBSCRIBE: u8 = 8;
const PKT_SUBACK: u8 = 9;
const PKT_PINGREQ: u8 = 12;
const PKT_PINGRESP: u8 = 13;
const PKT_DISCONNECT: u8 = 14;

// [M] Hàm khớp tên topic thực tế với bộ lọc chứa wildcard chuẩn MQTT v3.1.1 ('+' khớp 1 cấp, '#' khớp mọi cấp cuối)
fn topic_matches(filter: &str, topic: &str) -> bool { // [M]
    let f_levels: Vec<&str> = filter.split('/').collect(); // [M]
    let t_levels: Vec<&str> = topic.split('/').collect(); // [M]

    let mut i = 0; // [M]
    while i < f_levels.len() { // [M]
        match f_levels[i] { // [M]
            "#" => return true, // [M] '#' khớp từ cấp hiện tại trở về sau (kể cả 0 cấp)
            "+" => { // [M] '+' khớp đúng 1 cấp bất kỳ
                if i >= t_levels.len() { // [M] Topic thực tế ngắn hơn filter -> không khớp
                    return false; // [M]
                } // [M]
            } // [M]
            level => { // [M] Cấp chữ thường: phải khớp chính xác từng ký tự
                if i >= t_levels.len() || t_levels[i] != level { // [M]
                    return false; // [M]
                } // [M]
            } // [M]
        } // [M]
        i += 1; // [M]
    } // [M]

    // [M] Trường hợp đặc biệt chuẩn MQTT: "esp32/#" cũng khớp với chính "esp32"
    if i == t_levels.len() { // [M]
        return true; // [M]
    } // [M]
    false // [M]
} // [M]

struct BrokerState {
    // Ánh xạ: Topic Filter (có thể chứa + hoặc #) -> Danh sách (Client ID, Kênh gửi)
    subscriptions: RwLock<HashMap<String, Vec<(String, mpsc::Sender<Bytes>)>>>,
    // [M] Lưu bản tin Retained cuối cùng theo từng tên Topic cụ thể (Topic -> Payload)
    retained: RwLock<HashMap<String, Bytes>>, // [M]
}

impl BrokerState {
    fn new() -> Self {
        Self {
            subscriptions: RwLock::new(HashMap::new()),
            retained: RwLock::new(HashMap::new()), // [M]
        }
    }

    // [M] Đăng ký filter và trả về danh sách các bản tin Retained đang khớp với filter đó
    async fn subscribe(
        &self,
        filter: String,
        client_id: String,
        tx: mpsc::Sender<Bytes>,
    ) -> Vec<(String, Bytes)> { // [M]
        {
            let mut subs = self.subscriptions.write().await;
            let list = subs.entry(filter.clone()).or_default();
            if let Some(existing) = list.iter_mut().find(|(id, _)| id == &client_id) {
                existing.1 = tx;
            } else {
                list.push((client_id, tx));
            }
        }

        // [M] Tìm toàn bộ bản tin Retained khớp với topic filter vừa đăng ký
        let retained = self.retained.read().await; // [M]
        retained // [M]
            .iter() // [M]
            .filter(|(topic, _)| topic_matches(&filter, topic)) // [M]
            .map(|(topic, payload)| (topic.clone(), payload.clone())) // [M]
            .collect() // [M]
    }

    // [M] Cập nhật hoặc xóa bản tin Retained (payload rỗng theo chuẩn MQTT nghĩa là xóa retained)
    async fn update_retained(&self, topic: &str, payload: Bytes) { // [M]
        let mut retained = self.retained.write().await; // [M]
        if payload.is_empty() { // [M]
            retained.remove(topic); // [M]
            println!("[RETAIN] Da xoa ban tin luu tru cua topic='{topic}'"); // [M]
        } else { // [M]
            retained.insert(topic.to_string(), payload); // [M]
            println!("[RETAIN] Da luu ban tin cuoi cua topic='{topic}'"); // [M]
        } // [M]
    } // [M]

    async fn remove_client(&self, client_id: &str) {
        let mut subs = self.subscriptions.write().await;
        for list in subs.values_mut() {
            list.retain(|(id, _)| id != client_id);
        }
        subs.retain(|_, list| !list.is_empty());
    }

    // [M] Duyệt toàn bộ filter để khớp wildcard (+, #) và chống gửi trùng cho cùng 1 Client ID
    async fn publish(&self, topic: &str, packet: Bytes) -> usize {
        let subs = self.subscriptions.read().await;
        let mut sent_clients = HashSet::new(); // [M] Ghi nhớ các client_id đã nhận gói này
        let mut delivered = 0;

        for (filter, list) in subs.iter() { // [M]
            if !topic_matches(filter, topic) { // [M] Bỏ qua các filter không khớp
                continue; // [M]
            } // [M]
            for (client_id, tx) in list { // [M]
                if sent_clients.insert(client_id.clone()) && tx.try_send(packet.clone()).is_ok() { // [M]
                    delivered += 1;
                }
            }
        }
        delivered
    }
}

fn encode_remaining_length(mut len: usize, out: &mut BytesMut) {
    loop {
        let mut encoded_byte = (len % 128) as u8;
        len /= 128;
        if len > 0 {
            encoded_byte |= 0x80;
        }
        out.put_u8(encoded_byte);
        if len == 0 {
            break;
        }
    }
}

async fn decode_remaining_length(reader: &mut OwnedReadHalf) -> io::Result<usize> {
    let mut multiplier = 1_usize;
    let mut value = 0_usize;
    for _ in 0..4 {
        let encoded_byte = reader.read_u8().await?;
        value += ((encoded_byte & 0x7F) as usize) * multiplier;
        if (encoded_byte & 0x80) == 0 {
            return Ok(value);
        }
        multiplier *= 128;
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidData,
        "Remaining Length vuot qua 4 byte chuan MQTT",
    ))
}

async fn read_mqtt_packet(
    reader: &mut OwnedReadHalf,
) -> io::Result<Option<(u8, u8, Bytes)>> {
    let header_byte = match reader.read_u8().await {
        Ok(b) => b,
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e),
    };

    let packet_type = header_byte >> 4;
    let flags = header_byte & 0x0F;
    let remaining_len = decode_remaining_length(reader).await?;

    let mut payload = vec![0u8; remaining_len];
    if remaining_len > 0 {
        reader.read_exact(&mut payload).await?;
    }

    Ok(Some((packet_type, flags, Bytes::from(payload))))
}

fn read_mqtt_string(buf: &mut Bytes) -> Result<String, &'static str> {
    if buf.remaining() < 2 {
        return Err("Thieu 2 byte do dai chuoi MQTT");
    }
    let len = buf.get_u16() as usize;
    if buf.remaining() < len {
        return Err("Du lieu chuoi MQTT bi cat cut");
    }
    let bytes = buf.copy_to_bytes(len);
    String::from_utf8(bytes.to_vec()).map_err(|_| "Chuoi MQTT khong hop le UTF-8")
}

fn write_mqtt_string(out: &mut BytesMut, s: &str) {
    out.put_u16(s.len() as u16);
    out.put_slice(s.as_bytes());
}

// [M] Bổ sung tham số `retain: bool` để bật bit 0 (0x01) trong Fixed Header khi cần
fn build_publish_qos0(topic: &str, payload: &[u8], retain: bool) -> Bytes { // [M]
    let remaining_len = 2 + topic.len() + payload.len();
    let mut out = BytesMut::with_capacity(1 + 4 + remaining_len);
    let flags = if retain { 0x01 } else { 0x00 }; // [M] Bit thấp nhất của byte 0 là cờ RETAIN
    out.put_u8((PKT_PUBLISH << 4) | flags); // [M]
    encode_remaining_length(remaining_len, &mut out);
    write_mqtt_string(&mut out, topic);
    out.put_slice(payload);
    out.freeze()
}

async fn handle_client(stream: TcpStream, state: Arc<BrokerState>) -> Result<(), Box<dyn Error + Send + Sync>> {
    let peer = stream.peer_addr()?;
    let (mut reader, mut writer) = stream.into_split();
    let (tx, mut rx) = mpsc::channel::<Bytes>(64);

    let writer_task = tokio::spawn(async move {
        while let Some(frame) = rx.recv().await {
            if writer.write_all(&frame).await.is_err() {
                break;
            }
            let _ = writer.flush().await;
        }
    });

    let Some((pkt_type, _flags, mut connect_buf)) = read_mqtt_packet(&mut reader).await? else {
        return Ok(());
    };
    if pkt_type != PKT_CONNECT {
        return Err(format!("Goi dau tien tu {peer} khong phai CONNECT (type={pkt_type})").into());
    }

    let proto_name = read_mqtt_string(&mut connect_buf)?;
    if connect_buf.remaining() < 4 {
        return Err("Header CONNECT qua ngan".into());
    }
    let proto_level = connect_buf.get_u8();
    let _connect_flags = connect_buf.get_u8();
    let keep_alive = connect_buf.get_u16();
    let raw_client_id = read_mqtt_string(&mut connect_buf)?;
    let client_id = if raw_client_id.is_empty() {
        format!("anon-{peer}")
    } else {
        raw_client_id
    };

    println!(
        "[CONNECT] client='{client_id}' ({peer}) | proto={proto_name} v{proto_level} | keep_alive={keep_alive}s"
    );

    let _ = tx.send(Bytes::from_static(&[PKT_CONNACK << 4, 0x02, 0x00, 0x00])).await;

    while let Some((pkt_type, flags, mut buf)) = read_mqtt_packet(&mut reader).await? {
        match pkt_type {
            PKT_PUBLISH => {
                let qos = (flags >> 1) & 0x03;
                let retain = (flags & 0x01) != 0; // [M] Đọc cờ RETAIN từ bit 0 của Fixed Header
                let topic = read_mqtt_string(&mut buf)?;
                if qos > 0 {
                    if buf.remaining() < 2 {
                        return Err("Thieu Packet ID trong PUBLISH QoS > 0".into());
                    }
                    let _packet_id = buf.get_u16();
                }
                let payload = buf.copy_to_bytes(buf.remaining());

                if retain { // [M] Nếu cờ RETAIN bật -> lưu bản tin vào bộ nhớ Broker
                    state.update_retained(&topic, payload.clone()).await; // [M]
                } // [M]

                // [M] Khi phát trực tiếp tới các subscriber đang online, cờ RETAIN đặt về false theo chuẩn MQTT
                let out_pkt = build_publish_qos0(&topic, &payload, false); // [M]
                let count = state.publish(&topic, out_pkt).await;

                println!(
                    "[PUBLISH] '{client_id}' -> topic='{topic}' ({}B, retain={retain}) | Chuyen toi {count} subscriber", // [M]
                    payload.len()
                );
            }
            PKT_SUBSCRIBE => {
                if buf.remaining() < 2 {
                    return Err("Thieu Packet ID trong SUBSCRIBE".into());
                }
                let packet_id = buf.get_u16();
                let mut return_codes = Vec::new();
                let mut retained_to_send = Vec::new(); // [M] Gom các bản tin Retained khớp để gửi ngay sau SUBACK

                while buf.has_remaining() {
                    let topic_filter = read_mqtt_string(&mut buf)?;
                    if !buf.has_remaining() {
                        return Err("Thieu byte Requested QoS trong SUBSCRIBE".into());
                    }
                    let _req_qos = buf.get_u8();
                    let matched_retained = state // [M]
                        .subscribe(topic_filter.clone(), client_id.clone(), tx.clone())
                        .await;
                    retained_to_send.extend(matched_retained); // [M]
                    println!("[SUBSCRIBE] '{client_id}' dang ky filter='{topic_filter}'");
                    return_codes.push(0x00);
                }

                // Gửi SUBACK trước
                let rem_len = 2 + return_codes.len();
                let mut suback = BytesMut::with_capacity(2 + rem_len);
                suback.put_u8(PKT_SUBACK << 4);
                encode_remaining_length(rem_len, &mut suback);
                suback.put_u16(packet_id);
                suback.put_slice(&return_codes);
                let _ = tx.send(suback.freeze()).await;

                // [M] Đẩy ngay các bản tin Retained khớp filter xuống Subscriber mới (kèm cờ RETAIN = true)
                for (r_topic, r_payload) in retained_to_send { // [M]
                    let pkt = build_publish_qos0(&r_topic, &r_payload, true); // [M]
                    let _ = tx.send(pkt).await; // [M]
                } // [M]
            }
            PKT_PINGREQ => {
                let _ = tx.send(Bytes::from_static(&[PKT_PINGRESP << 4, 0x00])).await;
            }
            PKT_DISCONNECT => {
                println!("[DISCONNECT] '{client_id}' ngat ket noi chu dong.");
                break;
            }
            other => {
                println!("[WARN] Bo qua goi tin chua ho tro: type={other}");
            }
        }
    }

    state.remove_client(&client_id).await;
    drop(tx);
    let _ = writer_task.await;
    println!("[CLOSED] Da don dep phien cua '{client_id}'");
    Ok(())
}

async fn run_broker(addr: SocketAddr) -> Result<(), Box<dyn Error>> {
    let listener = TcpListener::bind(addr).await?;
    let state = Arc::new(BrokerState::new());
    println!("[MQTT v3.1.1 BROKER] Dang lang nghe TCP tai {addr} (Wildcard +/# & Retain: ON)"); // [M]

    loop {
        let (stream, _) = listener.accept().await?;
        let st = Arc::clone(&state);
        tokio::spawn(async move {
            if let Err(e) = handle_client(stream, st).await {
                eprintln!("[BROKER ERR] {e}");
            }
        });
    }
}

fn build_connect_packet(client_id: &str, keep_alive_secs: u16) -> Bytes {
    let rem_len = 10 + 2 + client_id.len();
    let mut out = BytesMut::with_capacity(2 + rem_len);
    out.put_u8(PKT_CONNECT << 4);
    encode_remaining_length(rem_len, &mut out);
    write_mqtt_string(&mut out, "MQTT");
    out.put_u8(4);
    out.put_u8(0x02);
    out.put_u16(keep_alive_secs);
    write_mqtt_string(&mut out, client_id);
    out.freeze()
}

async fn run_sub_client(addr: SocketAddr, topic: &str) -> Result<(), Box<dyn Error>> {
    let stream = TcpStream::connect(addr).await?;
    let (mut reader, mut writer) = stream.into_split();

    writer.write_all(&build_connect_packet("rust-cli-sub", 15)).await?;
    let _ = read_mqtt_packet(&mut reader).await?;

    let rem_len = 2 + 2 + topic.len() + 1;
    let mut sub = BytesMut::with_capacity(2 + rem_len);
    sub.put_u8((PKT_SUBSCRIBE << 4) | 0x02);
    encode_remaining_length(rem_len, &mut sub);
    sub.put_u16(1);
    write_mqtt_string(&mut sub, topic);
    sub.put_u8(0);
    writer.write_all(&sub).await?;
    let _ = read_mqtt_packet(&mut reader).await?;

    println!("[SUB CLIENT] Da dang ky filter='{topic}'. Dang cho ban tin...\n");

    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(Duration::from_secs(10));
        loop {
            ticker.tick().await;
            if writer.write_all(&[PKT_PINGREQ << 4, 0x00]).await.is_err() {
                break;
            }
        }
    });

    while let Some((pkt_type, flags, mut buf)) = read_mqtt_packet(&mut reader).await? {
        if pkt_type == PKT_PUBLISH {
            let qos = (flags >> 1) & 0x03;
            let retain = (flags & 0x01) != 0; // [M] Hiển thị nhãn [RETAINED] nếu đây là tin lưu trữ từ Broker
            let t = read_mqtt_string(&mut buf).unwrap_or_default();
            if qos > 0 && buf.remaining() >= 2 {
                let _ = buf.get_u16();
            }
            let msg = String::from_utf8_lossy(buf.chunk());
            let tag = if retain { " [RETAINED]" } else { "" }; // [M]
            println!("[MSG <- {t}{tag}] {msg}"); // [M]
        }
    }
    Ok(())
}

// [M] Bổ sung tham số `retain: bool` cho Publisher CLI
async fn run_pub_client(addr: SocketAddr, topic: &str, message: &str, retain: bool) -> Result<(), Box<dyn Error>> { // [M]
    let stream = TcpStream::connect(addr).await?;
    let (mut reader, mut writer) = stream.into_split();

    writer.write_all(&build_connect_packet("rust-cli-pub", 15)).await?;
    let _ = read_mqtt_packet(&mut reader).await?;

    writer.write_all(&build_publish_qos0(topic, message.as_bytes(), retain)).await?; // [M]
    writer.write_all(&[PKT_DISCONNECT << 4, 0x00]).await?;
    writer.flush().await?;
    println!("[PUB CLIENT] Da gui '{message}' toi topic='{topic}' (retain={retain})"); // [M]
    Ok(())
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = env::args().skip(1).collect();
    let mode = args.first().map(String::as_str).unwrap_or("broker");
    let addr: SocketAddr = "127.0.0.1:11883".parse()?;

    match mode {
        "broker" => {
            let bind_addr: SocketAddr = args
                .get(1)
                .map(String::as_str)
                .unwrap_or("0.0.0.0:11883")
                .parse()?;
            run_broker(bind_addr).await?;
        }
        "sub" => {
            let topic = args.get(1).map(String::as_str).unwrap_or("esp32/#");
            run_sub_client(addr, topic).await?;
        }
        "pub" => {
            let topic = args.get(1).map(String::as_str).unwrap_or("esp32/room1/temp");
            let msg = args.get(2).map(String::as_str).unwrap_or("28.5C");
            let retain = args.get(3).map(String::as_str) == Some("--retain"); // [M] Truyền thêm --retain để lưu bản tin
            run_pub_client(addr, topic, msg, retain).await?;
        }
        _ => {
            println!("Cach dung:");
            println!("  1) Chay Broker : cargo run -- broker [0.0.0.0:11883]");
            println!("  2) Subscriber  : cargo run -- sub \"esp32/+/temp\"  (hoac \"esp32/#\")"); // [M]
            println!("  3) Publisher   : cargo run -- pub <topic> <message> [--retain]"); // [M]
        }
    }

    Ok(())
}


// 2. Chạy và kiểm tra Wildcard (+, #) & Retained Message
// Terminal 1 (Chạy Broker):
// cargo run -- broker
// Terminal 2 (Bắn 1 bản tin có --retain TRƯỚC KHI mở Subscriber):
// cargo run -- pub esp32/livingroom/temp "26.8C" --retain
// Terminal 3 (Mở Subscriber với Wildcard +):
// cargo run -- sub "esp32/+/temp"
// (Ngay khi kết nối, Terminal 3 lập tức nhận [MSG <- esp32/livingroom/temp [RETAINED]] 26.8C dù tin đã được gửi từ trước!)
// Terminal 2 (Thử bắn thêm 2 topic để kiểm chứng +):
// # Khớp với "esp32/+/temp" -> Terminal 3 nhận được
// cargo run -- pub esp32/kitchen/temp "31.2C"

// # Không khớp (khác cấp cuối) -> Terminal 3 KHÔNG nhận
// cargo run -- pub esp32/kitchen/humidity "70%"
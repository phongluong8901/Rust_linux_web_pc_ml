// Sang Bước 3 (bước cuối của mini-mqtt-broker): bổ sung QoS 1 (PUBLISH $\rightarrow$ PUBACK) và Last Will and Testament (LWT) — tự động phát bản tin "trăn trối" (offline) khi thiết bị IoT/ESP32 mất điện hoặc rớt mạng đột ngột mà không gửi gói DISCONNECT.
use bytes::{Buf, BufMut, Bytes, BytesMut};
use std::collections::{HashMap, HashSet};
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

// [M] Cấu trúc lưu bản tin trăn trối (Last Will and Testament) đăng ký lúc CONNECT
struct LastWill { // [M]
    topic: String, // [M]
    message: Bytes, // [M]
    retain: bool, // [M]
} // [M]

fn topic_matches(filter: &str, topic: &str) -> bool {
    let f_levels: Vec<&str> = filter.split('/').collect();
    let t_levels: Vec<&str> = topic.split('/').collect();

    let mut i = 0;
    while i < f_levels.len() {
        match f_levels[i] {
            "#" => return true,
            "+" => {
                if i >= t_levels.len() {
                    return false;
                }
            }
            level => {
                if i >= t_levels.len() || t_levels[i] != level {
                    return false;
                }
            }
        }
        i += 1;
    }

    i == t_levels.len()
}

struct BrokerState {
    subscriptions: RwLock<HashMap<String, Vec<(String, mpsc::Sender<Bytes>)>>>,
    retained: RwLock<HashMap<String, Bytes>>,
}

impl BrokerState {
    fn new() -> Self {
        Self {
            subscriptions: RwLock::new(HashMap::new()),
            retained: RwLock::new(HashMap::new()),
        }
    }

    async fn subscribe(
        &self,
        filter: String,
        client_id: String,
        tx: mpsc::Sender<Bytes>,
    ) -> Vec<(String, Bytes)> {
        {
            let mut subs = self.subscriptions.write().await;
            let list = subs.entry(filter.clone()).or_default();
            if let Some(existing) = list.iter_mut().find(|(id, _)| id == &client_id) {
                existing.1 = tx;
            } else {
                list.push((client_id, tx));
            }
        }

        let retained = self.retained.read().await;
        retained
            .iter()
            .filter(|(topic, _)| topic_matches(&filter, topic))
            .map(|(topic, payload)| (topic.clone(), payload.clone()))
            .collect()
    }

    async fn update_retained(&self, topic: &str, payload: Bytes) {
        let mut retained = self.retained.write().await;
        if payload.is_empty() {
            retained.remove(topic);
            println!("[RETAIN] Da xoa ban tin luu tru cua topic='{topic}'");
        } else {
            retained.insert(topic.to_string(), payload);
            println!("[RETAIN] Da luu ban tin cuoi cua topic='{topic}'");
        }
    }

    async fn remove_client(&self, client_id: &str) {
        let mut subs = self.subscriptions.write().await;
        for list in subs.values_mut() {
            list.retain(|(id, _)| id != client_id);
        }
        subs.retain(|_, list| !list.is_empty());
    }

    async fn publish(&self, topic: &str, packet: Bytes) -> usize {
        let subs = self.subscriptions.read().await;
        let mut sent_clients = HashSet::new();
        let mut delivered = 0;

        for (filter, list) in subs.iter() {
            if !topic_matches(filter, topic) {
                continue;
            }
            for (client_id, tx) in list {
                if sent_clients.insert(client_id.clone()) && tx.try_send(packet.clone()).is_ok() {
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

// [M] Đọc mảng byte có 2-byte độ dài đứng trước (dùng cho Will Message dạng nhị phân hoặc text)
fn read_mqtt_bytes(buf: &mut Bytes) -> Result<Bytes, &'static str> { // [M]
    if buf.remaining() < 2 { // [M]
        return Err("Thieu 2 byte do dai payload MQTT"); // [M]
    } // [M]
    let len = buf.get_u16() as usize; // [M]
    if buf.remaining() < len { // [M]
        return Err("Du lieu payload MQTT bi cat cut"); // [M]
    } // [M]
    Ok(buf.copy_to_bytes(len)) // [M]
} // [M]

fn write_mqtt_string(out: &mut BytesMut, s: &str) {
    out.put_u16(s.len() as u16);
    out.put_slice(s.as_bytes());
}

fn build_publish_qos0(topic: &str, payload: &[u8], retain: bool) -> Bytes {
    let remaining_len = 2 + topic.len() + payload.len();
    let mut out = BytesMut::with_capacity(1 + 4 + remaining_len);
    let flags = if retain { 0x01 } else { 0x00 };
    out.put_u8((PKT_PUBLISH << 4) | flags);
    encode_remaining_length(remaining_len, &mut out);
    write_mqtt_string(&mut out, topic);
    out.put_slice(payload);
    out.freeze()
}

// [M] Đóng gói bản tin PUBLISH QoS 1 (có thêm 2 byte Packet Identifier ngay sau Topic)
fn build_publish_qos1(topic: &str, packet_id: u16, payload: &[u8], retain: bool) -> Bytes { // [M]
    let remaining_len = 2 + topic.len() + 2 + payload.len(); // [M]
    let mut out = BytesMut::with_capacity(1 + 4 + remaining_len); // [M]
    let flags = 0x02 | if retain { 0x01 } else { 0x00 }; // [M] QoS 1 = bit 1 bật (0x02)
    out.put_u8((PKT_PUBLISH << 4) | flags); // [M]
    encode_remaining_length(remaining_len, &mut out); // [M]
    write_mqtt_string(&mut out, topic); // [M]
    out.put_u16(packet_id); // [M] Ghi Packet ID để Broker trả PUBACK khớp đúng ID này
    out.put_slice(payload); // [M]
    out.freeze() // [M]
} // [M]

// [M] Đóng gói bản tin PUBACK xác nhận đã nhận PUBLISH QoS 1: [0x40, 0x02, pid_hi, pid_lo]
fn build_puback(packet_id: u16) -> Bytes { // [M]
    let mut out = BytesMut::with_capacity(4); // [M]
    out.put_u8(PKT_PUBACK << 4); // [M]
    out.put_u8(0x02); // [M] Remaining Length luôn cố định = 2 byte
    out.put_u16(packet_id); // [M]
    out.freeze() // [M]
} // [M]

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
    let connect_flags = connect_buf.get_u8(); // [M] Đọc byte cờ CONNECT để kiểm tra Will Flag (bit 2) và Will Retain (bit 5)
    let keep_alive = connect_buf.get_u16();
    let raw_client_id = read_mqtt_string(&mut connect_buf)?;
    let client_id = if raw_client_id.is_empty() {
        format!("anon-{peer}")
    } else {
        raw_client_id
    };

    // [M] Nếu Will Flag (0x04) bật -> đọc Will Topic và Will Message từ phần Payload của CONNECT
    let will_flag = (connect_flags & 0x04) != 0; // [M]
    let will_retain = (connect_flags & 0x20) != 0; // [M]
    let last_will = if will_flag { // [M]
        let topic = read_mqtt_string(&mut connect_buf)?; // [M]
        let message = read_mqtt_bytes(&mut connect_buf)?; // [M]
        println!("[LWT] '{client_id}' dang ky ban tin tran troi -> topic='{topic}' (retain={will_retain})"); // [M]
        Some(LastWill { topic, message, retain: will_retain }) // [M]
    } else { // [M]
        None // [M]
    }; // [M]

    println!(
        "[CONNECT] client='{client_id}' ({peer}) | proto={proto_name} v{proto_level} | keep_alive={keep_alive}s"
    );

    let _ = tx.send(Bytes::from_static(&[PKT_CONNACK << 4, 0x02, 0x00, 0x00])).await;

    let mut graceful_disconnect = false; // [M] Đánh dấu xem client có gửi gói DISCONNECT hợp lệ trước khi đóng không

    while let Some((pkt_type, flags, mut buf)) = read_mqtt_packet(&mut reader).await? {
        match pkt_type {
            PKT_PUBLISH => {
                let qos = (flags >> 1) & 0x03;
                let retain = (flags & 0x01) != 0;
                let topic = read_mqtt_string(&mut buf)?;

                // [M] Nếu QoS == 1: đọc Packet ID và gửi ngay PUBACK xác nhận lại cho Publisher
                let mut packet_id = None; // [M]
                if qos > 0 {
                    if buf.remaining() < 2 {
                        return Err("Thieu Packet ID trong PUBLISH QoS > 0".into());
                    }
                    let pid = buf.get_u16(); // [M]
                    packet_id = Some(pid); // [M]
                }
                let payload = buf.copy_to_bytes(buf.remaining());

                if retain {
                    state.update_retained(&topic, payload.clone()).await;
                }

                let out_pkt = build_publish_qos0(&topic, &payload, false);
                let count = state.publish(&topic, out_pkt).await;

                if qos == 1 { // [M] Phản hồi PUBACK ngay sau khi đã định tuyến xong
                    if let Some(pid) = packet_id { // [M]
                        let _ = tx.send(build_puback(pid)).await; // [M]
                    } // [M]
                } // [M]

                println!(
                    "[PUBLISH QoS {qos}] '{client_id}' -> topic='{topic}' ({}B, retain={retain}) | Chuyen toi {count} sub", // [M]
                    payload.len()
                );
            }
            PKT_SUBSCRIBE => {
                if buf.remaining() < 2 {
                    return Err("Thieu Packet ID trong SUBSCRIBE".into());
                }
                let packet_id = buf.get_u16();
                let mut return_codes = Vec::new();
                let mut retained_to_send = Vec::new();

                while buf.has_remaining() {
                    let topic_filter = read_mqtt_string(&mut buf)?;
                    if !buf.has_remaining() {
                        return Err("Thieu byte Requested QoS trong SUBSCRIBE".into());
                    }
                    let req_qos = buf.get_u8().min(1); // [M] Hỗ trợ tối đa QoS 1
                    let matched_retained = state
                        .subscribe(topic_filter.clone(), client_id.clone(), tx.clone())
                        .await;
                    retained_to_send.extend(matched_retained);
                    println!("[SUBSCRIBE] '{client_id}' dang ky filter='{topic_filter}' (max_qos={req_qos})");
                    return_codes.push(req_qos); // [M]
                }

                let rem_len = 2 + return_codes.len();
                let mut suback = BytesMut::with_capacity(2 + rem_len);
                suback.put_u8(PKT_SUBACK << 4);
                encode_remaining_length(rem_len, &mut suback);
                suback.put_u16(packet_id);
                suback.put_slice(&return_codes);
                let _ = tx.send(suback.freeze()).await;

                for (r_topic, r_payload) in retained_to_send {
                    let pkt = build_publish_qos0(&r_topic, &r_payload, true);
                    let _ = tx.send(pkt).await;
                }
            }
            PKT_PINGREQ => {
                let _ = tx.send(Bytes::from_static(&[PKT_PINGRESP << 4, 0x00])).await;
            }
            PKT_DISCONNECT => {
                graceful_disconnect = true; // [M] Đóng kết nối có chủ đích -> HỦY bản tin LWT
                println!("[DISCONNECT] '{client_id}' ngat ket noi chu dong.");
                break;
            }
            other => {
                println!("[WARN] Bo qua goi tin chua ho tro: type={other}");
            }
        }
    }

    state.remove_client(&client_id).await;

    // [M] Nếu thiết bị mất kết nối đột ngột (không gửi DISCONNECT) -> kích hoạt phát LWT
    if !graceful_disconnect { // [M]
        if let Some(will) = last_will { // [M]
            if will.retain { // [M]
                state.update_retained(&will.topic, will.message.clone()).await; // [M]
            } // [M]
            let will_pkt = build_publish_qos0(&will.topic, &will.message, false); // [M]
            let count = state.publish(&will.topic, will_pkt).await; // [M]
            println!( // [M]
                "[LWT TRIGGERED] '{client_id}' mat ket noi dot ngot! Phat '{}' toi topic='{}' ({count} sub)",
                String::from_utf8_lossy(&will.message),
                will.topic
            );
        } // [M]
    } // [M]

    drop(tx);
    let _ = writer_task.await;
    println!("[CLOSED] Da don dep phien cua '{client_id}'");
    Ok(())
}

async fn run_broker(addr: SocketAddr) -> Result<(), Box<dyn Error>> {
    let listener = TcpListener::bind(addr).await?;
    let state = Arc::new(BrokerState::new());
    println!("[MQTT v3.1.1 BROKER] Dang lang nghe TCP tai {addr} (Wildcard +/#, Retain, QoS 1, LWT: ON)"); // [M]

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

// [M] Mở rộng build_connect_packet hỗ trợ đính kèm tùy chọn Last Will (topic, message, retain)
fn build_connect_packet(client_id: &str, keep_alive_secs: u16, will: Option<(&str, &str, bool)>) -> Bytes { // [M]
    let mut flags = 0x02_u8; // Clean Session = 1
    let mut rem_len = 10 + 2 + client_id.len();
    if let Some((w_topic, w_msg, w_retain)) = will { // [M]
        flags |= 0x04; // Will Flag = 1
        if w_retain {
            flags |= 0x20; // Will Retain = 1
        }
        rem_len += 2 + w_topic.len() + 2 + w_msg.len(); // [M]
    } // [M]

    let mut out = BytesMut::with_capacity(2 + rem_len);
    out.put_u8(PKT_CONNECT << 4);
    encode_remaining_length(rem_len, &mut out);
    write_mqtt_string(&mut out, "MQTT");
    out.put_u8(4);
    out.put_u8(flags);
    out.put_u16(keep_alive_secs);
    write_mqtt_string(&mut out, client_id);
    if let Some((w_topic, w_msg, _)) = will { // [M]
        write_mqtt_string(&mut out, w_topic); // [M]
        write_mqtt_string(&mut out, w_msg); // [M]
    } // [M]
    out.freeze()
}

async fn run_sub_client(addr: SocketAddr, topic: &str) -> Result<(), Box<dyn Error>> {
    let stream = TcpStream::connect(addr).await?;
    let (mut reader, mut writer) = stream.into_split();

    writer.write_all(&build_connect_packet("rust-cli-sub", 15, None)).await?; // [M]
    let _ = read_mqtt_packet(&mut reader).await?;

    let rem_len = 2 + 2 + topic.len() + 1;
    let mut sub = BytesMut::with_capacity(2 + rem_len);
    sub.put_u8((PKT_SUBSCRIBE << 4) | 0x02);
    encode_remaining_length(rem_len, &mut sub);
    sub.put_u16(1);
    write_mqtt_string(&mut sub, topic);
    sub.put_u8(1); // [M] Yêu cầu hỗ trợ tới QoS 1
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
            let retain = (flags & 0x01) != 0;
            let t = read_mqtt_string(&mut buf).unwrap_or_default();
            if qos > 0 && buf.remaining() >= 2 {
                let _ = buf.get_u16();
            }
            let msg = String::from_utf8_lossy(buf.chunk());
            let tag = if retain { " [RETAINED]" } else { "" };
            println!("[MSG <- {t}{tag}] {msg}");
        }
    }
    Ok(())
}

// [M] Hỗ trợ gửi PUBLISH ở cả QoS 0 và QoS 1 (chờ và xác minh gói PUBACK trả về từ Broker)
async fn run_pub_client(
    addr: SocketAddr,
    topic: &str,
    message: &str,
    qos1: bool, // [M]
    retain: bool,
) -> Result<(), Box<dyn Error>> {
    let stream = TcpStream::connect(addr).await?;
    let (mut reader, mut writer) = stream.into_split();

    writer.write_all(&build_connect_packet("rust-cli-pub", 15, None)).await?;
    let _ = read_mqtt_packet(&mut reader).await?;

    if qos1 { // [M] Chế độ QoS 1: gửi kèm Packet ID = 42 và chờ PUBACK xác nhận
        let pid = 42_u16; // [M]
        writer.write_all(&build_publish_qos1(topic, pid, message.as_bytes(), retain)).await?; // [M]
        if let Some((pkt_type, _, mut buf)) = read_mqtt_packet(&mut reader).await? { // [M]
            if pkt_type == PKT_PUBACK && buf.remaining() >= 2 { // [M]
                let ack_pid = buf.get_u16(); // [M]
                println!("[PUB QoS 1] Nhan PUBACK tu Broker cho Packet ID = {ack_pid}!"); // [M]
            } // [M]
        } // [M]
    } else {
        writer.write_all(&build_publish_qos0(topic, message.as_bytes(), retain)).await?;
    }

    writer.write_all(&[PKT_DISCONNECT << 4, 0x00]).await?;
    writer.flush().await?;
    println!("[PUB CLIENT] Da gui '{message}' toi topic='{topic}' (qos={}, retain={retain})", if qos1 { 1 } else { 0 });
    Ok(())
}

// [M] Mô phỏng thiết bị ESP32 đăng ký LWT ("offline"), gửi "online", rồi mất kết nối đột ngột sau 2 giây
async fn run_lwt_device(addr: SocketAddr) -> Result<(), Box<dyn Error>> { // [M]
    let stream = TcpStream::connect(addr).await?; // [M]
    let (mut reader, mut writer) = stream.into_split(); // [M]

    let will = Some(("esp32/node1/status", "offline (mat ket noi dot ngot!)", true)); // [M]
    writer.write_all(&build_connect_packet("esp32-node1", 15, will)).await?; // [M]
    let _ = read_mqtt_packet(&mut reader).await?; // Đọc CONNACK

    writer.write_all(&build_publish_qos0("esp32/node1/status", b"online", true)).await?; // [M]
    println!("[ESP32 SIM] Da ket noi, dang ky LWT va gui 'online'. Gia lap mat dien sau 2 giay..."); // [M]
    tokio::time::sleep(Duration::from_secs(2)).await; // [M]

    // [M] Thoát hàm ngay lập tức KHÔNG gửi PKT_DISCONNECT -> TCP bị đóng đột ngột -> Broker kích hoạt LWT!
    println!("[ESP32 SIM] *BUP* - Mat dien dot ngot (khong gui DISCONNECT)!"); // [M]
    Ok(()) // [M]
} // [M]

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
            let qos1 = args.iter().any(|a| a == "--qos1"); // [M] Bật QoS 1 nếu có cờ --qos1
            let retain = args.iter().any(|a| a == "--retain"); // [M] Bật Retain nếu có cờ --retain
            run_pub_client(addr, topic, msg, qos1, retain).await?;
        }
        "lwt" => run_lwt_device(addr).await?, // [M] Chạy mô phỏng thiết bị rớt mạng kích hoạt LWT
        _ => {
            println!("Cach dung:");
            println!("  1) Broker     : cargo run -- broker [0.0.0.0:11883]");
            println!("  2) Subscriber : cargo run -- sub \"esp32/#\"");
            println!("  3) Publisher  : cargo run -- pub <topic> <msg> [--qos1] [--retain]"); // [M]
            println!("  4) Test LWT   : cargo run -- lwt"); // [M]
        }
    }

    Ok(())
}

// 2. Chạy và kiểm tra QoS 1 & Last Will (LWT)
// Terminal 1 (Chạy Broker):
// cargo run -- broker
// Terminal 2 (Mở Subscriber theo dõi esp32/#):
// cargo run -- sub "esp32/#"
// Terminal 3 (Test lần lượt QoS 1 và LWT):
// # 1. Gửi tin QoS 1 -> Terminal 3 nhận "Nhan PUBACK tu Broker cho Packet ID = 42!"
// cargo run -- pub esp32/room1/temp "29.1C" --qos1

// # 2. Giả lập ESP32 rớt mạng -> Terminal 2 nhận "online", 2 giây sau tự động nhận "offline (mat ket noi dot ngot!)"
// cargo run -- lwt

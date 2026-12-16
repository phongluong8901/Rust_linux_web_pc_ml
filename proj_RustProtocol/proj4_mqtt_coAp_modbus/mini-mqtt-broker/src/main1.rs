use bytes::{Buf, BufMut, Bytes, BytesMut}; // Thao tác đọc/ghi byte Big-Endian và cắt lát zero-copy
use std::collections::HashMap; // Lưu bảng ánh xạ Topic -> danh sách kênh gửi tới các Subscriber
use std::env; // Đọc tham số dòng lệnh (broker / sub / pub)
use std::error::Error; // Kiểu lỗi tổng quát Box<dyn Error>
use std::io; // Xử lý lỗi EOF khi thiết bị đóng kết nối
use std::net::SocketAddr; // Địa chỉ IP:Port lắng nghe TCP (mặc định 0.0.0.0:1883)
use std::sync::Arc; // Chia sẻ trạng thái Broker an toàn giữa các task kết nối
use std::time::Duration; // Chu kỳ gửi PINGREQ giữ kết nối phía Client test
use tokio::io::{AsyncReadExt, AsyncWriteExt}; // Đọc/ghi luồng TCP bất đồng bộ
use tokio::net::tcp::OwnedReadHalf; // Nửa đọc TCP tách rời để tránh lỗi hủy đọc giữa chừng
use tokio::net::{TcpListener, TcpStream}; // Socket TCP Server & Client
use tokio::sync::{mpsc, RwLock}; // Kênh đẩy gói tin tới từng Client và khóa đọc/ghi bảng topic

// Các mã loại gói tin điều khiển (Control Packet Type - 4 bit cao của byte đầu tiên)
const PKT_CONNECT: u8 = 1;
const PKT_CONNACK: u8 = 2;
const PKT_PUBLISH: u8 = 3;
const PKT_PUBACK: u8 = 4;
const PKT_SUBSCRIBE: u8 = 8;
const PKT_SUBACK: u8 = 9;
const PKT_PINGREQ: u8 = 12;
const PKT_PINGRESP: u8 = 13;
const PKT_DISCONNECT: u8 = 14;

// Trạng thái dùng chung của toàn bộ MQTT Broker
struct BrokerState {
    // Ánh xạ: Tên Topic -> Danh sách (Client ID, Kênh gửi gói tin tới Client đó)
    subscriptions: RwLock<HashMap<String, Vec<(String, mpsc::Sender<Bytes>)>>>,
}

impl BrokerState {
    fn new() -> Self {
        Self {
            subscriptions: RwLock::new(HashMap::new()),
        }
    }

    // Đăng ký một Client vào Topic
    async fn subscribe(&self, topic: String, client_id: String, tx: mpsc::Sender<Bytes>) {
        let mut subs = self.subscriptions.write().await;
        let list = subs.entry(topic).or_default();
        // Cập nhật kênh nếu client_id đã đăng ký topic này trước đó
        if let Some(existing) = list.iter_mut().find(|(id, _)| id == &client_id) {
            existing.1 = tx;
        } else {
            list.push((client_id, tx));
        }
    }

    // Xóa toàn bộ đăng ký của một Client khi ngắt kết nối
    async fn remove_client(&self, client_id: &str) {
        let mut subs = self.subscriptions.write().await;
        for list in subs.values_mut() {
            list.retain(|(id, _)| id != client_id);
        }
        subs.retain(|_, list| !list.is_empty());
    }

    // Phát gói PUBLISH tới tất cả Client đang theo dõi topic này
    async fn publish(&self, topic: &str, packet: Bytes) -> usize {
        let subs = self.subscriptions.read().await;
        let Some(list) = subs.get(topic) else {
            return 0;
        };
        let mut delivered = 0;
        for (_, tx) in list {
            // Dùng try_send để không bị chặn nếu 1 thiết bị IoT đọc chậm
            if tx.try_send(packet.clone()).is_ok() {
                delivered += 1;
            }
        }
        delivered
    }
}

// Mã hóa trường Remaining Length theo chuẩn Variable Byte Integer của MQTT (1 đến 4 byte)
fn encode_remaining_length(mut len: usize, out: &mut BytesMut) {
    loop {
        let mut encoded_byte = (len % 128) as u8;
        len /= 128;
        // Nếu còn phần dư, bật bit cao nhất (0x80) báo hiệu còn byte tiếp theo
        if len > 0 {
            encoded_byte |= 0x80;
        }
        out.put_u8(encoded_byte);
        if len == 0 {
            break;
        }
    }
}

// Giải mã trường Remaining Length từ luồng TCP (tối đa 4 byte, giá trị tối đa 256MB)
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

// Đọc 1 khung gói tin MQTT hoàn chỉnh từ TCP: trả về (packet_type, flags, payload_bytes)
async fn read_mqtt_packet(
    reader: &mut OwnedReadHalf,
) -> io::Result<Option<(u8, u8, Bytes)>> {
    // Byte 0: 4 bit cao là Packet Type, 4 bit thấp là Flags
    let header_byte = match reader.read_u8().await {
        Ok(b) => b,
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None), // Đóng kết nối sạch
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

// Đọc chuỗi UTF-8 chuẩn MQTT: [2 byte độ dài Big-Endian][Nội dung UTF-8]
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

// Ghi chuỗi UTF-8 chuẩn MQTT vào bộ đệm
fn write_mqtt_string(out: &mut BytesMut, s: &str) {
    out.put_u16(s.len() as u16);
    out.put_slice(s.as_bytes());
}

// Đóng gói bản tin PUBLISH QoS 0 để đẩy xuống các Subscriber
fn build_publish_qos0(topic: &str, payload: &[u8]) -> Bytes {
    let remaining_len = 2 + topic.len() + payload.len();
    let mut out = BytesMut::with_capacity(1 + 4 + remaining_len);
    out.put_u8(PKT_PUBLISH << 4); // Type = 3 (PUBLISH), DUP = 0, QoS = 0, RETAIN = 0
    encode_remaining_length(remaining_len, &mut out);
    write_mqtt_string(&mut out, topic);
    out.put_slice(payload);
    out.freeze()
}

// Xử lý vòng đời 1 kết nối thiết bị/Client trên Broker
async fn handle_client(stream: TcpStream, state: Arc<BrokerState>) -> Result<(), Box<dyn Error + Send + Sync>> {
    let peer = stream.peer_addr()?;
    // Tách đôi socket thành luồng đọc và luồng ghi độc lập để không bao giờ xung đột I/O
    let (mut reader, mut writer) = stream.into_split();
    let (tx, mut rx) = mpsc::channel::<Bytes>(64);

    // Task nền chuyên đẩy các gói tin từ kênh `rx` ra TCP socket
    let writer_task = tokio::spawn(async move {
        while let Some(frame) = rx.recv().await {
            if writer.write_all(&frame).await.is_err() {
                break;
            }
            let _ = writer.flush().await;
        }
    });

    // 1. Gói đầu tiên bắt buộc phải là CONNECT
    let Some((pkt_type, _flags, mut connect_buf)) = read_mqtt_packet(&mut reader).await? else {
        return Ok(());
    };
    if pkt_type != PKT_CONNECT {
        return Err(format!("Goi dau tien tu {peer} khong phai CONNECT (type={pkt_type})").into());
    }

    let proto_name = read_mqtt_string(&mut connect_buf)?; // Thường là "MQTT"
    if connect_buf.remaining() < 4 {
        return Err("Header CONNECT qua ngan".into());
    }
    let proto_level = connect_buf.get_u8(); // 4 = MQTT v3.1.1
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

    // Gửi CONNACK: Fixed Header [0x20, 0x02], Variable Header [SessionPresent=0x00, ReturnCode=0x00 (Accepted)]
    let _ = tx.send(Bytes::from_static(&[PKT_CONNACK << 4, 0x02, 0x00, 0x00])).await;

    // 2. Vòng lặp xử lý các gói tin tiếp theo trong phiên MQTT
    while let Some((pkt_type, flags, mut buf)) = read_mqtt_packet(&mut reader).await? {
        match pkt_type {
            PKT_PUBLISH => {
                let qos = (flags >> 1) & 0x03;
                let topic = read_mqtt_string(&mut buf)?;
                // Nếu QoS > 0 thì Variable Header có thêm 2 byte Packet Identifier
                if qos > 0 {
                    if buf.remaining() < 2 {
                        return Err("Thieu Packet ID trong PUBLISH QoS > 0".into());
                    }
                    let _packet_id = buf.get_u16();
                }
                let payload = buf.copy_to_bytes(buf.remaining());
                let out_pkt = build_publish_qos0(&topic, &payload);
                let count = state.publish(&topic, out_pkt).await;

                println!(
                    "[PUBLISH] '{client_id}' -> topic='{topic}' ({}B) | Chuyen toi {count} subscriber",
                    payload.len()
                );
            }
            PKT_SUBSCRIBE => {
                if buf.remaining() < 2 {
                    return Err("Thieu Packet ID trong SUBSCRIBE".into());
                }
                let packet_id = buf.get_u16();
                let mut return_codes = Vec::new();

                // Một gói SUBSCRIBE có thể đăng ký nhiều topic cùng lúc
                while buf.has_remaining() {
                    let topic_filter = read_mqtt_string(&mut buf)?;
                    if !buf.has_remaining() {
                        return Err("Thieu byte Requested QoS trong SUBSCRIBE".into());
                    }
                    let _req_qos = buf.get_u8();
                    state
                        .subscribe(topic_filter.clone(), client_id.clone(), tx.clone())
                        .await;
                    println!("[SUBSCRIBE] '{client_id}' dang ky topic='{topic_filter}'");
                    return_codes.push(0x00); // Chấp nhận với mức QoS 0
                }

                // Đóng gói SUBACK: [0x90][RemainingLen][PacketID (2B)][ReturnCodes...]
                let rem_len = 2 + return_codes.len();
                let mut suback = BytesMut::with_capacity(2 + rem_len);
                suback.put_u8(PKT_SUBACK << 4);
                encode_remaining_length(rem_len, &mut suback);
                suback.put_u16(packet_id);
                suback.put_slice(&return_codes);
                let _ = tx.send(suback.freeze()).await;
            }
            PKT_PINGREQ => {
                // Trả lời ngay PINGRESP [0xD0, 0x00] để giữ sống kết nối với ESP32/Client
                let _ = tx.send(Bytes::from_static(&[PKT_PINGRESP << 4, 0x00])).await;
            }
            PKT_DISCONNECT => {
                println!("[DISCONNECT] '{client_id}' ngat ket noi chu dong.");
                break;
            }
            other => {
                println!("[WARN] Bo qua goi tin chua ho tro o Buoc 1: type={other}");
            }
        }
    }

    // Dọn dẹp tài nguyên khi Client thoát
    state.remove_client(&client_id).await;
    drop(tx);
    let _ = writer_task.await;
    println!("[CLOSED] Da don dep phien cua '{client_id}'");
    Ok(())
}

// Khởi chạy MQTT Broker Server
async fn run_broker(addr: SocketAddr) -> Result<(), Box<dyn Error>> {
    let listener = TcpListener::bind(addr).await?;
    let state = Arc::new(BrokerState::new());
    println!("[MQTT v3.1.1 BROKER] Dang lang nghe TCP tai {addr}");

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

// Tạo gói CONNECT MQTT v3.1.1 cho Client CLI tích hợp
fn build_connect_packet(client_id: &str, keep_alive_secs: u16) -> Bytes {
    let rem_len = 10 + 2 + client_id.len();
    let mut out = BytesMut::with_capacity(2 + rem_len);
    out.put_u8(PKT_CONNECT << 4);
    encode_remaining_length(rem_len, &mut out);
    write_mqtt_string(&mut out, "MQTT"); // Protocol Name
    out.put_u8(4);                       // Protocol Level 4 = v3.1.1
    out.put_u8(0x02);                    // Clean Session = 1
    out.put_u16(keep_alive_secs);
    write_mqtt_string(&mut out, client_id);
    out.freeze()
}

// Chế độ Subscriber CLI tích hợp để test Broker ngay trên PowerShell
async fn run_sub_client(addr: SocketAddr, topic: &str) -> Result<(), Box<dyn Error>> {
    let stream = TcpStream::connect(addr).await?;
    let (mut reader, mut writer) = stream.into_split();

    writer.write_all(&build_connect_packet("rust-cli-sub", 15)).await?;
    let _ = read_mqtt_packet(&mut reader).await?; // Đọc CONNACK

    // Gửi gói SUBSCRIBE (Packet ID = 1)
    let rem_len = 2 + 2 + topic.len() + 1;
    let mut sub = BytesMut::with_capacity(2 + rem_len);
    sub.put_u8((PKT_SUBSCRIBE << 4) | 0x02); // MQTT 3.1.1 bắt buộc flags = 0x02 cho SUBSCRIBE
    encode_remaining_length(rem_len, &mut sub);
    sub.put_u16(1); // Packet Identifier
    write_mqtt_string(&mut sub, topic);
    sub.put_u8(0);  // Requested QoS 0
    writer.write_all(&sub).await?;
    let _ = read_mqtt_packet(&mut reader).await?; // Đọc SUBACK

    println!("[SUB CLIENT] Da dang ky topic='{topic}'. Dang cho ban tin...\n");

    // Task nền gửi PINGREQ mỗi 10s để giữ kết nối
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
            let t = read_mqtt_string(&mut buf).unwrap_or_default();
            if qos > 0 && buf.remaining() >= 2 {
                let _ = buf.get_u16();
            }
            let msg = String::from_utf8_lossy(buf.chunk());
            println!("[MSG <- {t}] {msg}");
        }
    }
    Ok(())
}

// Chế độ Publisher CLI tích hợp để bắn bản tin lên Broker
async fn run_pub_client(addr: SocketAddr, topic: &str, message: &str) -> Result<(), Box<dyn Error>> {
    let stream = TcpStream::connect(addr).await?;
    let (mut reader, mut writer) = stream.into_split();

    writer.write_all(&build_connect_packet("rust-cli-pub", 15)).await?;
    let _ = read_mqtt_packet(&mut reader).await?; // Đọc CONNACK

    writer.write_all(&build_publish_qos0(topic, message.as_bytes())).await?;
    writer.write_all(&[PKT_DISCONNECT << 4, 0x00]).await?;
    writer.flush().await?;
    println!("[PUB CLIENT] Da gui '{message}' toi topic='{topic}'");
    Ok(())
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = env::args().skip(1).collect();
    let mode = args.first().map(String::as_str).unwrap_or("broker");
    let addr: SocketAddr = "127.0.0.1:11883".parse()?; // Dùng cổng 11883 để tránh đụng dịch vụ nền nếu có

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
            let topic = args.get(1).map(String::as_str).unwrap_or("esp32/telemetry");
            run_sub_client(addr, topic).await?;
        }
        "pub" => {
            let topic = args.get(1).map(String::as_str).unwrap_or("esp32/telemetry");
            let msg = args.get(2).map(String::as_str).unwrap_or("temp=27.5C");
            run_pub_client(addr, topic, msg).await?;
        }
        _ => {
            println!("Cach dung:");
            println!("  1) Chay Broker : cargo run -- broker [0.0.0.0:11883]");
            println!("  2) Subscriber  : cargo run -- sub <topic>");
            println!("  3) Publisher   : cargo run -- pub <topic> <message>");
        }
    }

    Ok(())
}

// 4. Chạy và kiểm tra trên 3 cửa sổ PowerShell
// Terminal 1 (Chạy MQTT Broker lắng nghe trên 0.0.0.0:11883):
// cargo run -- broker
// Terminal 2 (Mở Subscriber theo dõi esp32/telemetry):
// cargo run -- sub esp32/telemetry
// Terminal 3 (Bắn thử bản tin từ Publisher CLI hoặc từ mosquitto_pub):
// cargo run -- pub esp32/telemetry "cpu=34%,temp=41.2C"

// # Hoặc nếu máy bạn đã cài Mosquitto:
// # mosquitto_pub -h 127.0.0.1 -p 11883 -t "esp32/telemetry" -m "hello-from-mosquitt

// Sang Bước 3 (bước cuối của quic-multistream & Nhóm 1): tích hợp kênh Unreliable Datagram (send_datagram / read_datagram — chuẩn RFC 9221) chạy song song với các Reliable Streams trên cùng 1 kết nối QUIC (phù hợp cho dữ liệu telemetry, vị trí robot/game, khung hình video cần độ trễ cực thấp và chấp nhận mất gói).

use bytes::Bytes; // [M] Kiểu bộ đệm byte bất biến dùng để gửi/nhận QUIC Datagram
use quinn::{ClientConfig, Endpoint, ServerConfig};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::RootCertStore;
use std::env;
use std::error::Error;
use std::fs;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::time::sleep;

const CERT_PATH: &str = "quic_cert.der";
const KEY_PATH: &str = "quic_key.der";

fn load_or_generate_cert() -> Result<(CertificateDer<'static>, PrivateKeyDer<'static>), Box<dyn Error>> {
    if Path::new(CERT_PATH).exists() && Path::new(KEY_PATH).exists() {
        let cert_bytes = fs::read(CERT_PATH)?;
        let key_bytes = fs::read(KEY_PATH)?;
        return Ok((
            CertificateDer::from(cert_bytes),
            PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key_bytes)),
        ));
    }

    let certified = rcgen::generate_simple_self_signed(vec![
        "localhost".to_string(),
        "127.0.0.1".to_string(),
    ])?;
    let cert_der = certified.cert.der().clone();
    let key_der = certified.key_pair.serialize_der();

    fs::write(CERT_PATH, cert_der.as_ref())?;
    fs::write(KEY_PATH, &key_der)?;
    println!("[CERT] Da sinh chung chi self-signed: {CERT_PATH}, {KEY_PATH}");

    Ok((
        cert_der,
        PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key_der)),
    ))
}

async fn run_server(addr: SocketAddr) -> Result<(), Box<dyn Error>> {
    let (cert_der, key_der) = load_or_generate_cert()?;
    let server_config = ServerConfig::with_single_cert(vec![cert_der], key_der)?;

    let endpoint = Endpoint::server(server_config, addr)?;
    println!("[QUIC SERVER] Dang lang nghe UDP tai {addr}");

    while let Some(incoming) = endpoint.accept().await {
        tokio::spawn(async move {
            match incoming.await {
                Ok(conn) => {
                    let remote = conn.remote_address();
                    println!(
                        "[QUIC SERVER] Client ket noi: {remote} (Max Datagram: {:?} B)", // [M] In kích thước tối đa mỗi gói Datagram được phép gửi
                        conn.max_datagram_size() // [M]
                    );

                    // [M] Task riêng nhận và phản hồi các gói Unreliable Datagram chạy song song với Streams
                    let dgram_conn = conn.clone(); // [M] Clone handle kết nối QUIC để dùng trong task Datagram
                    tokio::spawn(async move { // [M]
                        while let Ok(dgram) = dgram_conn.read_datagram().await { // [M] Chờ đọc từng gói Datagram thô (không đảm bảo thứ tự/gửi lại)
                            let msg = String::from_utf8_lossy(&dgram); // [M] Chuyển payload sang chuỗi để in log
                            println!("[QUIC SERVER <- {remote} | DATAGRAM] {msg}"); // [M]
                            let reply = format!("[DGRAM ECHO] {msg}"); // [M] Tạo gói Datagram phản hồi
                            if let Err(e) = dgram_conn.send_datagram(Bytes::from(reply)) { // [M] Gửi trả ngay lập tức không cần mở stream
                                eprintln!("[QUIC SERVER ERR] Loi gui datagram: {e}"); // [M]
                                break; // [M]
                            } // [M]
                        } // [M]
                    }); // [M]

                    // Vòng lặp xử lý các Reliable Bidirectional Streams như ở Bước 2
                    while let Ok((mut send, mut recv)) = conn.accept_bi().await {
                        tokio::spawn(async move {
                            let stream_id = send.id();
                            match recv.read_to_end(64 * 1024).await {
                                Ok(data) => {
                                    let msg = String::from_utf8_lossy(&data);
                                    println!("[QUIC SERVER <- {remote} | Stream {stream_id}] {msg}");

                                    if msg.starts_with("SLOW:") {
                                        sleep(Duration::from_secs(2)).await;
                                    }

                                    let reply = format!("[QUIC ECHO | Stream {stream_id}] {msg}");
                                    if let Err(e) = send.write_all(reply.as_bytes()).await {
                                        eprintln!("[QUIC SERVER ERR] Loi ghi stream {stream_id}: {e}");
                                        return;
                                    }
                                    let _ = send.finish();
                                }
                                Err(e) => {
                                    eprintln!("[QUIC SERVER ERR] Loi doc stream {stream_id}: {e}");
                                }
                            }
                        });
                    }
                    println!("[QUIC SERVER] Dong ket noi: {remote}");
                }
                Err(e) => eprintln!("[QUIC SERVER ERR] Bat tay that bai: {e}"),
            }
        });
    }

    Ok(())
}

async fn run_client(server_addr: SocketAddr) -> Result<(), Box<dyn Error>> {
    if !Path::new(CERT_PATH).exists() {
        return Err(format!("Chua tim thay {CERT_PATH}. Hay chay 'server' truoc!").into());
    }

    let cert_bytes = fs::read(CERT_PATH)?;
    let mut roots = RootCertStore::empty();
    roots.add(CertificateDer::from(cert_bytes))?;

    let client_config = ClientConfig::with_root_certificates(Arc::new(roots))?;
    let mut endpoint = Endpoint::client("0.0.0.0:0".parse()?)?;
    endpoint.set_default_client_config(client_config);

    println!("[QUIC CLIENT] Dang ket noi UDP/TLS1.3 toi {server_addr}...");
    let conn = endpoint.connect(server_addr, "localhost")?.await?;
    println!(
        "[QUIC CLIENT] Bat tay QUIC thanh cong! (RTT: {:?} | Max Datagram: {:?} B)\n", // [M] In kèm giới hạn kích thước Datagram
        conn.rtt(),
        conn.max_datagram_size() // [M]
    );

    let tasks = vec![
        ("Stream-Cham", "SLOW: Tai du lieu lon (mat 2s)"),
        ("Stream-Nhanh-1", "FAST: Tin nhan uu tien #1"),
        ("Stream-Nhanh-2", "FAST: Tin nhan uu tien #2"),
    ];

    let started = Instant::now();
    let mut handles = Vec::new();

    // 1. Khởi chạy 3 Reliable Bidirectional Streams song song
    for (label, payload) in tasks {
        let conn_clone = conn.clone();
        let handle = tokio::spawn(async move {
            let (mut send, mut recv) = conn_clone.open_bi().await?;
            let sid = send.id();
            println!(
                "[+{:>6.1} ms] [{label} | ID {sid}] -> Gui: {payload}",
                started.elapsed().as_secs_f64() * 1000.0
            );

            send.write_all(payload.as_bytes()).await?;
            send.finish()?;

            let resp = recv.read_to_end(64 * 1024).await?;
            println!(
                "[+{:>6.1} ms] [{label} | ID {sid}] <- Nhan: {}",
                started.elapsed().as_secs_f64() * 1000.0,
                String::from_utf8_lossy(&resp)
            );
            Ok::<(), Box<dyn Error + Send + Sync>>(())
        });
        handles.push(handle);
    }

    // 2. [M] Khởi chạy song song luồng gửi/nhận 3 gói Unreliable Datagram (giả lập telemetry cảm biến mỗi 400ms)
    let dgram_conn = conn.clone(); // [M] Dùng chung đúng kết nối QUIC hiện tại
    let dgram_handle = tokio::spawn(async move { // [M]
        for seq in 1..=3 { // [M] Gửi liên tiếp 3 gói telemetry
            let payload = format!("TELEMETRY seq={seq} temp=36.{seq}C"); // [M] Nội dung gói Datagram
            println!( // [M]
                "[+{:>6.1} ms] [DATAGRAM #{seq}] -> Gui: {payload}",
                started.elapsed().as_secs_f64() * 1000.0
            );
            dgram_conn.send_datagram(Bytes::from(payload))?; // [M] Đẩy thẳng gói Datagram (không có overhead mở stream/ACK)

            let resp = dgram_conn.read_datagram().await?; // [M] Nhận gói Datagram phản hồi từ Server
            println!( // [M]
                "[+{:>6.1} ms] [DATAGRAM #{seq}] <- Nhan: {}",
                started.elapsed().as_secs_f64() * 1000.0,
                String::from_utf8_lossy(&resp)
            );
            sleep(Duration::from_millis(400)).await; // [M] Nghỉ 400ms trước khi bắn gói telemetry tiếp theo
        } // [M]
        Ok::<(), Box<dyn Error + Send + Sync>>(()) // [M]
    }); // [M]
    handles.push(dgram_handle); // [M] Đưa vào danh sách chờ hoàn tất chung với các Stream

    for h in handles {
        h.await?.map_err(|e| e as Box<dyn Error>)?;
    }

    println!(
        "\n[DONE] Hoan tat 3 Reliable Streams + 3 Unreliable Datagrams song song trong {:.1} ms!", // [M] Cập nhật tổng kết
        started.elapsed().as_secs_f64() * 1000.0
    );

    conn.close(0u32.into(), b"client done");
    endpoint.wait_idle().await;

    Ok(())
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let _ = rustls::crypto::ring::default_provider().install_default();

    let mode = env::args().nth(1).unwrap_or_else(|| "server".to_string());
    let addr_str = env::args()
        .nth(2)
        .unwrap_or_else(|| "127.0.0.1:17444".to_string());
    let addr: SocketAddr = addr_str.parse()?;

    match mode.as_str() {
        "server" => run_server(addr).await?,
        "client" => run_client(addr).await?,
        _ => {
            println!("Cach dung:");
            println!("  Server: cargo run -- server [127.0.0.1:17444]");
            println!("  Client: cargo run -- client [127.0.0.1:17444]");
        }
    }

    Ok(())
}

// 3. Chạy và kiểm tra
// Terminal 1 (QUIC Server):
// cargo run -- server 127.0.0.1:17444
// Terminal 2 (QUIC Client):
// cargo run -- client 127.0.0.1:17444
// Bạn sẽ thấy Stream-Nhanh-1, Stream-Nhanh-2 và cả 3 gói DATAGRAM đều đi về liên tục trong lúc Stream-Cham vẫn đang chờ xử lý 2 giây — tất cả chạy trên cùng 1 kết nối UDP/TLS 1.3 duy nhất.

// Sang Bước 2 của quic-multistream: mở nhiều Bidirectional Stream độc lập song song trên cùng 1 kết nối QUIC để kiểm chứng khả năng tránh Head-of-Line (HoL) Blocking — khi Stream #1 bị xử lý chậm (giả lập trễ 2 giây), Stream #2 và Stream #3 vẫn hoàn thành ngay lập tức mà không phải chờ.

use quinn::{ClientConfig, Endpoint, ServerConfig};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::RootCertStore;
use std::env;
use std::error::Error;
use std::fs;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant}; // [M] Đo thời gian hoàn thành từng stream (Instant) và tạo độ trễ giả lập (Duration)
use tokio::time::sleep; // [M] Hàm ngủ bất đồng bộ để giả lập 1 stream xử lý nặng mất 2 giây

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
                    println!("[QUIC SERVER] Client ket noi: {remote}");

                    // Chấp nhận nhiều stream đồng thời trên cùng 1 kết nối QUIC
                    while let Ok((mut send, mut recv)) = conn.accept_bi().await {
                        // [M] Đẩy từng stream sang 1 task tokio riêng để các stream chạy song song, không chặn nhau
                        tokio::spawn(async move { // [M]
                            let stream_id = send.id();
                            match recv.read_to_end(64 * 1024).await {
                                Ok(data) => {
                                    let msg = String::from_utf8_lossy(&data);
                                    println!("[QUIC SERVER <- {remote} | Stream {stream_id}] {msg}");

                                    // [M] Nếu gói tin bắt đầu bằng "SLOW:", giả lập tác vụ nặng mất 2 giây
                                    if msg.starts_with("SLOW:") { // [M]
                                        sleep(Duration::from_secs(2)).await; // [M] Chỉ làm chậm riêng stream này, các stream khác vẫn trả về ngay
                                    } // [M]

                                    let reply = format!("[QUIC ECHO | Stream {stream_id}] {msg}");
                                    if let Err(e) = send.write_all(reply.as_bytes()).await {
                                        eprintln!("[QUIC SERVER ERR] Loi ghi stream {stream_id}: {e}"); // [M] In kèm ID stream bị lỗi
                                        return; // [M] Thoát riêng task của stream này
                                    }
                                    let _ = send.finish();
                                }
                                Err(e) => {
                                    eprintln!("[QUIC SERVER ERR] Loi doc stream {stream_id}: {e}"); // [M]
                                }
                            }
                        }); // [M]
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
    println!("[QUIC CLIENT] Bat tay QUIC thanh cong! (RTT: {:?})\n", conn.rtt());

    // [M] Danh sách 3 tác vụ sẽ mở trên 3 stream độc lập của CÙNG 1 kết nối QUIC
    let tasks = vec![ // [M]
        ("Stream-Cham", "SLOW: Tai du lieu lon (mat 2s)"), // [M] Stream 1 gửi trước nhưng bị Server xử lý chậm 2s
        ("Stream-Nhanh-1", "FAST: Tin nhan uu tien #1"), // [M] Stream 2 gửi sau nhưng sẽ về trước
        ("Stream-Nhanh-2", "FAST: Tin nhan uu tien #2"), // [M] Stream 3 gửi sau nhưng cũng về ngay lập tức
    ]; // [M]

    let started = Instant::now(); // [M] Mốc thời gian bắt đầu gửi đồng loạt 3 stream
    let mut handles = Vec::new(); // [M] Lưu JoinHandle để chờ tất cả các stream hoàn tất

    for (label, payload) in tasks { // [M] Duyệt và khởi chạy song song từng stream
        let conn_clone = conn.clone(); // [M] Clone handle kết nối QUIC (rất nhẹ, dùng chung 1 kết nối UDP)
        let handle = tokio::spawn(async move { // [M] Mở và xử lý mỗi stream trên 1 task riêng
            let (mut send, mut recv) = conn_clone.open_bi().await?; // [M] Mở 1 Bidirectional Stream mới độc lập
            let sid = send.id(); // [M] Lấy ID của stream vừa mở
            println!( // [M] In thời điểm bắt đầu gửi
                "[+{:>6.1} ms] [{label} | ID {sid}] -> Gui: {payload}",
                started.elapsed().as_secs_f64() * 1000.0
            );

            send.write_all(payload.as_bytes()).await?; // [M] Gửi dữ liệu trên stream
            send.finish()?; // [M] Đóng chiều gửi (FIN)

            let resp = recv.read_to_end(64 * 1024).await?; // [M] Chờ phản hồi riêng của stream này
            println!( // [M] In thời điểm nhận xong để thấy rõ Stream nhanh không bị Stream chậm chặn
                "[+{:>6.1} ms] [{label} | ID {sid}] <- Nhan: {}",
                started.elapsed().as_secs_f64() * 1000.0,
                String::from_utf8_lossy(&resp)
            );
            Ok::<(), Box<dyn Error + Send + Sync>>(()) // [M] Trả về kết quả của task
        }); // [M]
        handles.push(handle); // [M] Gom handle vào danh sách chờ
    } // [M]

    for h in handles {
        h.await?.map_err(|e| e as Box<dyn Error>)?; // [M] Ép kiểu rõ từ Box<dyn Error + Send + Sync> sang Box<dyn Error>
    }


    println!( // [M] In tổng thời gian toàn phiên (chỉ ~2s thay vì cộng dồn)
        "\n[DONE] Hoan tat ca 3 stream song song trong {:.1} ms!",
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

// 2. Chạy và quan sát kết quả
// Terminal 1 (QUIC Server):
// cargo run -- server 127.0.0.1:17444
// Terminal 2 (QUIC Client):
// cargo run -- client 127.0.0.1:17444
// Bạn sẽ thấy Stream-Nhanh-1 và Stream-Nhanh-2 nhận phản hồi chỉ sau vài mili-giây, trong khi Stream-Cham hoàn thành ở mốc ~2000 ms — chứng minh rõ các stream trên QUIC hoàn toàn độc lập.

use quinn::{ClientConfig, Endpoint, ServerConfig}; // Import Endpoint (quản lý UDP socket QUIC) và cấu hình Server/Client
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer}; // Các kiểu chứng chỉ và khóa bí mật dạng nhị phân DER
use rustls::RootCertStore; // Kho chứa chứng chỉ tin cậy phía Client
use std::env; // Đọc tham số dòng lệnh (server / client)
use std::error::Error; // Kiểu lỗi tổng quát Box<dyn Error>
use std::fs; // Lưu và đọc file chứng chỉ DER giữa tiến trình Server và Client
use std::net::SocketAddr; // Kiểu địa chỉ IP:Port cho UDP socket
use std::path::Path; // Kiểm tra sự tồn tại của file chứng chỉ
use std::sync::Arc; // Chia sẻ RootCertStore an toàn vào cấu hình ClientConfig

const CERT_PATH: &str = "quic_cert.der"; // File lưu chứng chỉ công khai của Server dạng nhị phân DER
const KEY_PATH: &str = "quic_key.der"; // File lưu khóa bí mật của Server dạng PKCS#8 DER

// Đảm bảo đã có cặp chứng chỉ self-signed cho localhost (nếu chưa có thì sinh mới bằng rcgen)
fn load_or_generate_cert() -> Result<(CertificateDer<'static>, PrivateKeyDer<'static>), Box<dyn Error>> {
    if Path::new(CERT_PATH).exists() && Path::new(KEY_PATH).exists() { // Kiểm tra nếu đã sinh từ lần chạy trước
        let cert_bytes = fs::read(CERT_PATH)?; // Đọc toàn bộ byte chứng chỉ từ đĩa
        let key_bytes = fs::read(KEY_PATH)?; // Đọc toàn bộ byte khóa bí mật từ đĩa
        return Ok((
            CertificateDer::from(cert_bytes), // Bọc thành CertificateDer
            PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key_bytes)), // Bọc thành PrivateKeyDer chuẩn PKCS#8
        ));
    }

    // Sinh nhanh chứng chỉ self-signed gắn tên miền SAN là "localhost" và "127.0.0.1"
    let certified = rcgen::generate_simple_self_signed(vec![
        "localhost".to_string(),
        "127.0.0.1".to_string(),
    ])?;
    let cert_der = certified.cert.der().clone(); // Lấy dữ liệu chứng chỉ dạng DER
    let key_der = certified.key_pair.serialize_der(); // Xuất khóa bí mật dạng PKCS#8 DER

    fs::write(CERT_PATH, cert_der.as_ref())?; // Lưu chứng chỉ ra file để Client có thể đọc và tin tưởng
    fs::write(KEY_PATH, &key_der)?; // Lưu khóa bí mật ra file cho Server dùng lại
    println!("[CERT] Da sinh chung chi self-signed: {CERT_PATH}, {KEY_PATH}");

    Ok((
        cert_der, // Trả về chứng chỉ
        PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key_der)), // Trả về khóa bí mật
    ))
}

// Chạy QUIC Server lắng nghe trên cổng UDP
async fn run_server(addr: SocketAddr) -> Result<(), Box<dyn Error>> {
    let (cert_der, key_der) = load_or_generate_cert()?; // Nạp hoặc sinh mới chứng chỉ Server
    let server_config = ServerConfig::with_single_cert(vec![cert_der], key_der)?; // Tạo cấu hình QUIC Server tích hợp TLS 1.3

    let endpoint = Endpoint::server(server_config, addr)?; // Mở UDP socket và khởi chạy QUIC Server Endpoint
    println!("[QUIC SERVER] Dang lang nghe UDP tai {addr}");

    while let Some(incoming) = endpoint.accept().await { // Chờ từng kết nối QUIC mới đến
        tokio::spawn(async move { // Xử lý mỗi kết nối trên 1 task bất đồng bộ riêng
            match incoming.await { // Hoàn tất bắt tay QUIC + TLS 1.3 (chỉ mất 1-RTT)
                Ok(conn) => {
                    let remote = conn.remote_address(); // Lấy địa chỉ IP:Port của Client
                    println!("[QUIC SERVER] Client ket noi: {remote}");

                    // Vòng lặp chấp nhận các Bidirectional Stream mà Client mở trên kết nối này
                    while let Ok((mut send, mut recv)) = conn.accept_bi().await {
                        let stream_id = send.id(); // Lấy ID duy nhất của stream hiện tại
                        match recv.read_to_end(64 * 1024).await { // Đọc toàn bộ dữ liệu trên stream (tối đa 64KB) cho tới FIN
                            Ok(data) => {
                                let msg = String::from_utf8_lossy(&data); // Chuyển byte sang chuỗi UTF-8 để in log
                                println!("[QUIC SERVER <- {remote} | Stream {stream_id}] {msg}");

                                let reply = format!("[QUIC ECHO | Stream {stream_id}] {msg}"); // Tạo chuỗi phản hồi
                                if let Err(e) = send.write_all(reply.as_bytes()).await { // Ghi phản hồi lại trên cùng stream
                                    eprintln!("[QUIC SERVER ERR] Loi ghi stream: {e}");
                                    break;
                                }
                                let _ = send.finish(); // Đóng chiều gửi (gửi cờ FIN) để Client biết đã hết dữ liệu
                            }
                            Err(e) => {
                                eprintln!("[QUIC SERVER ERR] Loi doc stream: {e}");
                                break;
                            }
                        }
                    }
                    println!("[QUIC SERVER] Dong ket noi: {remote}");
                }
                Err(e) => eprintln!("[QUIC SERVER ERR] Bat tay that bai: {e}"), // Bắt lỗi nếu bắt tay TLS/QUIC hỏng
            }
        });
    }

    Ok(())
}

// Chạy QUIC Client kết nối tới Server và mở 1 Bidirectional Stream
async fn run_client(server_addr: SocketAddr) -> Result<(), Box<dyn Error>> {
    if !Path::new(CERT_PATH).exists() { // Đảm bảo Server đã chạy trước để sinh file chứng chỉ
        return Err(format!("Chua tim thay {CERT_PATH}. Hay chay 'server' truoc!").into());
    }

    let cert_bytes = fs::read(CERT_PATH)?; // Đọc chứng chỉ của Server
    let mut roots = RootCertStore::empty(); // Tạo kho tin cậy trống
    roots.add(CertificateDer::from(cert_bytes))?; // Thêm chứng chỉ self-signed của Server vào kho tin cậy

    let client_config = ClientConfig::with_root_certificates(Arc::new(roots))?; // Tạo cấu hình QUIC Client
    let mut endpoint = Endpoint::client("0.0.0.0:0".parse()?)?; // Mở UDP socket cổng ngẫu nhiên ở phía Client
    endpoint.set_default_client_config(client_config); // Gắn cấu hình TLS mặc định cho Endpoint Client

    println!("[QUIC CLIENT] Dang ket noi UDP/TLS1.3 toi {server_addr}...");
    let conn = endpoint.connect(server_addr, "localhost")?.await?; // Kết nối và đối chiếu tên miền "localhost" với SAN
    println!("[QUIC CLIENT] Bat tay QUIC thanh cong! (RTT: {:?})", conn.rtt()); // In độ trễ khứ hồi thực tế

    let (mut send, mut recv) = conn.open_bi().await?; // Mở 1 Bidirectional Stream (vừa gửi vừa nhận)
    let payload = "Xin chao QUIC (UDP + TLS 1.3) tu Rust!"; // Dữ liệu gửi thử
    send.write_all(payload.as_bytes()).await?; // Ghi dữ liệu vào stream
    send.finish()?; // Gửi cờ FIN báo kết thúc chiều gửi

    let resp = recv.read_to_end(64 * 1024).await?; // Đọc toàn bộ phản hồi từ Server cho tới khi nhận FIN
    println!("[QUIC CLIENT <-] {}", String::from_utf8_lossy(&resp)); // In phản hồi ra màn hình

    conn.close(0u32.into(), b"client done"); // Gửi gói CONNECTION_CLOSE báo đóng kết nối gọn gàng
    endpoint.wait_idle().await; // Chờ Endpoint xả hết gói tin đóng kết nối trước khi thoát chương trình

    Ok(())
}

#[tokio::main] // Khởi chạy runtime bất đồng bộ tokio
async fn main() -> Result<(), Box<dyn Error>> {
    // Cài đặt backend mật mã ring mặc định cho rustls 0.23
    let _ = rustls::crypto::ring::default_provider().install_default();

    let mode = env::args().nth(1).unwrap_or_else(|| "server".to_string()); // Đọc chế độ chạy: server hoặc client
    let addr_str = env::args() // Đọc địa chỉ UDP (mặc định 127.0.0.1:17444 để tránh trùng cổng bị Windows giữ)
        .nth(2)
        .unwrap_or_else(|| "127.0.0.1:17444".to_string());
    let addr: SocketAddr = addr_str.parse()?; // Chuyển chuỗi địa chỉ sang kiểu SocketAddr

    match mode.as_str() {
        "server" => run_server(addr).await?, // Chạy QUIC Server
        "client" => run_client(addr).await?, // Chạy QUIC Client
        _ => {
            println!("Cach dung:");
            println!("  Server: cargo run -- server [127.0.0.1:17444]");
            println!("  Client: cargo run -- client [127.0.0.1:17444]");
        }
    }

    Ok(())
}


// 4. Chạy và kiểm tra trên 2 cửa sổ PowerShell
// Terminal 1 (QUIC Server):
// cargo run -- server 127.0.0.1:17444
// Terminal 2 (QUIC Client):
// cargo run -- client 127.0.0.1:17444

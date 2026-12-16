use bytes::{Buf, Bytes}; // Kiểu bộ đệm Bytes và trait Buf để đọc từng mảnh body HTTP/3
use futures_util::future::poll_fn; // Biến hàm poll_close của h3 driver thành Future để chạy nền
use http::{Request, Response, StatusCode}; // Các kiểu Request, Response, mã trạng thái chuẩn HTTP
use quinn::crypto::rustls::{QuicClientConfig, QuicServerConfig}; // Bộ chuyển đổi cấu hình rustls sang cấu hình QUIC của quinn
use quinn::{ClientConfig, Endpoint, ServerConfig}; // Endpoint UDP/QUIC và cấu hình Server/Client
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer}; // Các kiểu chứng chỉ và khóa bí mật dạng nhị phân DER
use rustls::RootCertStore; // Kho chứng chỉ tin cậy phía Client
use std::env; // Đọc tham số dòng lệnh (server / client)
use std::error::Error; // Kiểu lỗi tổng quát Box<dyn Error>
use std::fs; // Lưu và đọc file chứng chỉ DER giữa tiến trình Server và Client
use std::net::SocketAddr; // Kiểu địa chỉ IP:Port cho UDP socket
use std::path::Path; // Kiểm tra sự tồn tại của file chứng chỉ
use std::sync::Arc; // Chia sẻ cấu hình TLS/QUIC an toàn giữa các task

const CERT_PATH: &str = "h3_cert.der"; // File lưu chứng chỉ công khai của HTTP/3 Server
const KEY_PATH: &str = "h3_key.der"; // File lưu khóa bí mật của HTTP/3 Server
const ALPN_H3: &[u8] = b"h3"; // Mã đàm phán giao thức tầng ứng dụng (ALPN) bắt buộc cho HTTP/3

// Nạp chứng chỉ đã có hoặc sinh mới chứng chỉ self-signed cho localhost bằng rcgen
fn load_or_generate_cert() -> Result<(CertificateDer<'static>, PrivateKeyDer<'static>), Box<dyn Error>> {
    if Path::new(CERT_PATH).exists() && Path::new(KEY_PATH).exists() { // Tái sử dụng nếu file đã tồn tại
        let cert_bytes = fs::read(CERT_PATH)?; // Đọc toàn bộ byte chứng chỉ từ đĩa
        let key_bytes = fs::read(KEY_PATH)?; // Đọc toàn bộ byte khóa bí mật từ đĩa
        return Ok((
            CertificateDer::from(cert_bytes), // Bọc thành CertificateDer
            PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key_bytes)), // Bọc thành PrivateKeyDer chuẩn PKCS#8
        ));
    }

    // Sinh nhanh chứng chỉ self-signed gắn SAN cho "localhost" và "127.0.0.1"
    let certified = rcgen::generate_simple_self_signed(vec![
        "localhost".to_string(),
        "127.0.0.1".to_string(),
    ])?;
    let cert_der = certified.cert.der().clone(); // Lấy chứng chỉ dạng DER
    let key_der = certified.key_pair.serialize_der(); // Lấy khóa bí mật dạng PKCS#8 DER

    fs::write(CERT_PATH, cert_der.as_ref())?; // Lưu chứng chỉ ra file để Client đọc
    fs::write(KEY_PATH, &key_der)?; // Lưu khóa bí mật ra file cho Server
    println!("[CERT] Da sinh chung chi HTTP/3 self-signed: {CERT_PATH}, {KEY_PATH}");

    Ok((
        cert_der,
        PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key_der)),
    ))
}

// Chạy HTTP/3 Server thuần Rust lắng nghe trên UDP
async fn run_server(addr: SocketAddr) -> Result<(), Box<dyn Error>> {
    let (cert_der, key_der) = load_or_generate_cert()?; // Nạp cặp chứng chỉ Server

    // Xây dựng cấu hình TLS 1.3 của rustls
    let mut tls_config = rustls::ServerConfig::builder()
        .with_no_client_auth() // Không yêu cầu mTLS trong bài lab HTTP/3 cơ bản
        .with_single_cert(vec![cert_der], key_der)?; // Gắn chứng chỉ và khóa bí mật của Server
    tls_config.alpn_protocols = vec![ALPN_H3.to_vec()]; // Bắt buộc khai báo ALPN "h3" để đàm phán HTTP/3

    let quic_crypto = QuicServerConfig::try_from(tls_config)?; // Chuyển cấu hình TLS sang cấu hình mật mã QUIC
    let server_config = ServerConfig::with_crypto(Arc::new(quic_crypto)); // Tạo cấu hình QUIC Server

    let endpoint = Endpoint::server(server_config, addr)?; // Mở UDP socket và khởi chạy QUIC Endpoint
    println!("[HTTP/3 SERVER] Dang lang nghe UDP/QUIC tai https://{addr} (ALPN: h3)");

    while let Some(incoming) = endpoint.accept().await { // Chờ từng kết nối QUIC mới đến
        tokio::spawn(async move { // Xử lý mỗi kết nối trên 1 task tokio riêng
            match incoming.await { // Hoàn tất bắt tay QUIC + TLS 1.3
                Ok(conn) => {
                    let remote = conn.remote_address(); // Lấy địa chỉ IP:Port của Client
                    println!("[HTTP/3 SERVER] Client ket noi: {remote}");

                    // Bọc kết nối QUIC của quinn thành kết nối HTTP/3 của crate h3
                    let mut h3_conn = match h3::server::builder()
                        .build(h3_quinn::Connection::new(conn))
                        .await
                    {

                        Ok(c) => c,
                        Err(e) => {
                            eprintln!("[HTTP/3 ERR] Loi khoi tao phien h3: {e}");
                            return;
                        }
                    };

                    // Vòng lặp tiếp nhận từng HTTP/3 Request trên cùng kết nối QUIC
                    loop {
                        match h3_conn.accept().await {
                            Ok(Some(resolver)) => { // Nhận được 1 request mới cần giải mã header
                                tokio::spawn(async move { // Xử lý từng request song song (không chặn nhau)
                                    let (req, mut stream) = match resolver.resolve_request().await {
                                        Ok(pair) => pair, // Tách thành (HttpRequest, RequestStream)
                                        Err(e) => {
                                            eprintln!("[HTTP/3 ERR] Loi resolve request: {e}");
                                            return;
                                        }
                                    };

                                    println!(
                                        "[HTTP/3 <- {remote}] {} {} ({:?})",
                                        req.method(),
                                        req.uri().path(),
                                        req.version() // Sẽ in ra HTTP/3.0
                                    );

                                    // Định tuyến cơ bản theo đường dẫn URI
                                    let (status, body) = match req.uri().path() {
                                        "/" => (
                                            StatusCode::OK,
                                            "Xin chao tu HTTP/3 Server thuan Rust (QUIC + TLS 1.3)!",
                                        ),
                                        "/ping" => (StatusCode::OK, "pong-h3"),
                                        other => (
                                            StatusCode::NOT_FOUND,
                                            if other.is_empty() { "404" } else { "404 Not Found" },
                                        ),
                                    };

                                    // Tạo HTTP/3 Response Header
                                    let resp = Response::builder()
                                        .status(status)
                                        .header("content-type", "text/plain; charset=utf-8")
                                        .header("server", "rust-h3-quinn")
                                        .body(())
                                        .unwrap();

                                    if let Err(e) = stream.send_response(resp).await { // Gửi phần Header (nén bằng QPACK)
                                        eprintln!("[HTTP/3 ERR] Loi gui header: {e}");
                                        return;
                                    }
                                    if let Err(e) = stream.send_data(Bytes::from(body)).await { // Gửi phần Body
                                        eprintln!("[HTTP/3 ERR] Loi gui body: {e}");
                                        return;
                                    }
                                    let _ = stream.finish().await; // Đóng stream báo hiệu kết thúc Response
                                });
                            }
                            Ok(None) => break, // Client đã đóng kết nối HTTP/3 gọn gàng
                            Err(e) => {
                                eprintln!("[HTTP/3 ERR] Loi accept tu {remote}: {e}");
                                break;
                            }
                        }
                    }
                    println!("[HTTP/3 SERVER] Dong ket noi: {remote}");
                }
                Err(e) => eprintln!("[HTTP/3 ERR] Bat tay QUIC that bai: {e}"),
            }
        });
    }

    Ok(())
}

// Chạy HTTP/3 Client gửi thử request tới "/" và "/ping" trên cùng 1 kết nối QUIC
async fn run_client(server_addr: SocketAddr) -> Result<(), Box<dyn Error>> {
    if !Path::new(CERT_PATH).exists() { // Đảm bảo Server đã chạy trước để sinh chứng chỉ
        return Err(format!("Chua tim thay {CERT_PATH}. Hay chay 'server' truoc!").into());
    }

    let cert_bytes = fs::read(CERT_PATH)?; // Đọc chứng chỉ self-signed của Server
    let mut roots = RootCertStore::empty(); // Tạo kho tin cậy trống
    roots.add(CertificateDer::from(cert_bytes))?; // Thêm chứng chỉ Server vào kho tin cậy

    let mut tls_config = rustls::ClientConfig::builder()
        .with_root_certificates(roots) // Chỉ tin tưởng chứng chỉ của Server này
        .with_no_client_auth();
    tls_config.alpn_protocols = vec![ALPN_H3.to_vec()]; // Khai báo ALPN "h3" phía Client

    let quic_crypto = QuicClientConfig::try_from(tls_config)?; // Chuyển sang cấu hình QUIC Client
    let mut endpoint = Endpoint::client("0.0.0.0:0".parse()?)?; // Mở UDP socket cổng ngẫu nhiên
    endpoint.set_default_client_config(ClientConfig::new(Arc::new(quic_crypto))); // Gắn cấu hình mặc định

    println!("[HTTP/3 CLIENT] Dang ket noi QUIC toi {server_addr}...");
    let conn = endpoint.connect(server_addr, "localhost")?.await?; // Bắt tay QUIC + TLS 1.3
    println!("[HTTP/3 CLIENT] Ket noi thanh cong! (RTT: {:?})\n", conn.rtt());

    // Khởi tạo phiên HTTP/3 Client: trả về (driver chạy nền, send_request để gửi yêu cầu)
    let (mut driver, mut send_request) = h3::client::new(h3_quinn::Connection::new(conn)).await?;
    let driver_task = tokio::spawn(async move {
        let _ = poll_fn(|cx| driver.poll_close(cx)).await; // Giữ driver xử lý khung điều khiển HTTP/3 chạy liên tục
    });

    // Gửi lần lượt 2 HTTP/3 Request trên cùng 1 kết nối QUIC
    for path in ["/", "/ping"] {
        let uri = format!("https://localhost{path}"); // URL đích chuẩn HTTPS
        let req = Request::builder().uri(&uri).body(())?; // Tạo HTTP Request không có body

        let mut stream = send_request.send_request(req).await?; // Mở 1 stream mới và gửi Request Header
        stream.finish().await?; // Báo kết thúc phần gửi Request

        let resp = stream.recv_response().await?; // Chờ nhận Response Header từ Server
        let mut body_bytes = Vec::new(); // Bộ đệm gom toàn bộ các mảnh Body nhận được
        while let Some(mut chunk) = stream.recv_data().await? { // Đọc từng mảnh dữ liệu trả về
            let bytes = chunk.copy_to_bytes(chunk.remaining()); // Rút byte từ trait Buf
            body_bytes.extend_from_slice(&bytes); // Nối vào bộ đệm kết quả
        }

        println!(
            "[HTTP/3 CLIENT <- {path}] {:?} {} | Body: {}",
            resp.version(),
            resp.status(),
            String::from_utf8_lossy(&body_bytes)
        );
    }

    drop(send_request); // Hủy send_request để báo driver đóng kết nối HTTP/3 gọn gàng
    let _ = driver_task.await; // Chờ driver dừng hẳn
    endpoint.wait_idle().await; // Xả nốt các gói đóng kết nối UDP trước khi thoát

    Ok(())
}

#[tokio::main] // Khởi chạy runtime bất đồng bộ tokio
async fn main() -> Result<(), Box<dyn Error>> {
    let _ = rustls::crypto::ring::default_provider().install_default(); // Cài backend mật mã ring mặc định cho rustls

    let mode = env::args().nth(1).unwrap_or_else(|| "server".to_string()); // Tham số 1: server hoặc client
    let addr_str = env::args() // Tham số 2: địa chỉ UDP (mặc định 127.0.0.1:18443)
        .nth(2)
        .unwrap_or_else(|| "127.0.0.1:18443".to_string());
    let addr: SocketAddr = addr_str.parse()?; // Parse chuỗi địa chỉ sang SocketAddr

    match mode.as_str() {
        "server" => run_server(addr).await?, // Chạy HTTP/3 Server
        "client" => run_client(addr).await?, // Chạy HTTP/3 Client
        _ => {
            println!("Cach dung:");
            println!("  Server: cargo run -- server [127.0.0.1:18443]");
            println!("  Client: cargo run -- client [127.0.0.1:18443]");
        }
    }

    Ok(())
}

// 4. Chạy và kiểm tra trên 2 cửa sổ PowerShell
// Terminal 1 (HTTP/3 Server):
// cargo run -- server 127.0.0.1:18443
// Terminal 2 (HTTP/3 Client):
// cargo run -- client 127.0.0.1:18443

// Sang Bước 2 của mtls-echo-proxy: dựng mTLS Echo Server & Client bằng tokio-rustls, bật xác thực chứng chỉ Client (WebPkiClientVerifier) để Server chỉ chấp nhận client.crt (do Root CA ký) và từ chối ngay rogue_client.crt (tự ký).

use rcgen::{
    BasicConstraints, CertificateParams, DnType, ExtendedKeyUsagePurpose, IsCa, KeyPair,
    KeyUsagePurpose,
};
use std::env; // [M] Đọc tham số dòng lệnh để chọn chế độ: gen-certs / server / client / rogue
use std::error::Error;
use std::fs::{self, File}; // [M] Thêm File để mở đọc các file .crt và .key từ đĩa
use std::io::BufReader; // [M] Bộ đệm đọc file PEM cho rustls-pemfile
use std::path::Path;
use std::sync::Arc; // [M] Chia sẻ cấu hình TLS (ServerConfig/ClientConfig) an toàn giữa nhiều task tokio
use tokio::io::{AsyncReadExt, AsyncWriteExt}; // [M] Đọc/ghi dữ liệu bất đồng bộ trên luồng TlsStream
use tokio::net::{TcpListener, TcpStream}; // [M] Socket TCP cho Server và Client
use tokio_rustls::rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName}; // [M] Các kiểu dữ liệu chuẩn DER và tên miền cho TLS
use tokio_rustls::rustls::server::WebPkiClientVerifier; // [M] Bộ xác thực chứng chỉ Client dựa trên Root CA (cốt lõi của mTLS)
use tokio_rustls::rustls::{ClientConfig, RootCertStore, ServerConfig}; // [M] Cấu hình TLS cho phía Server và Client
use tokio_rustls::{TlsAcceptor, TlsConnector}; // [M] Bộ bắt tay TLS phía Server (Acceptor) và phía Client (Connector)

fn save_pem(dir: &Path, name: &str, cert_pem: &str, key_pem: &str) -> Result<(), Box<dyn Error>> {
    let cert_path = dir.join(format!("{name}.crt"));
    let key_path = dir.join(format!("{name}.key"));
    fs::write(&cert_path, cert_pem)?;
    fs::write(&key_path, key_pem)?;
    println!("  [OK] Da tao {} va {}", cert_path.display(), key_path.display());
    Ok(())
}

// [M] Đưa toàn bộ logic sinh chứng chỉ ở Bước 1 vào hàm riêng để gọi khi cần
fn generate_certs() -> Result<(), Box<dyn Error>> { // [M]
    let certs_dir = Path::new("certs");
    fs::create_dir_all(certs_dir)?;

    println!("[PKI] Bat dau sinh chuoi chung chi mTLS trong thu muc 'certs/'...\n");

    let ca_key = KeyPair::generate()?;
    let mut ca_params = CertificateParams::new(Vec::<String>::new())?;
    ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    ca_params.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
    ca_params
        .distinguished_name
        .push(DnType::CommonName, "RustProtocol Root CA");
    let ca_cert = ca_params.self_signed(&ca_key)?;
    save_pem(certs_dir, "ca", &ca_cert.pem(), &ca_key.serialize_pem())?;

    let server_key = KeyPair::generate()?;
    let mut server_params =
        CertificateParams::new(vec!["localhost".to_string(), "127.0.0.1".to_string()])?;
    server_params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    server_params
        .distinguished_name
        .push(DnType::CommonName, "mtls-server.local");
    let server_cert = server_params.signed_by(&server_key, &ca_cert, &ca_key)?;
    save_pem(
        certs_dir,
        "server",
        &server_cert.pem(),
        &server_key.serialize_pem(),
    )?;

    let client_key = KeyPair::generate()?;
    let mut client_params = CertificateParams::new(Vec::<String>::new())?;
    client_params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ClientAuth];
    client_params
        .distinguished_name
        .push(DnType::CommonName, "trusted-client-01");
    let client_cert = client_params.signed_by(&client_key, &ca_cert, &ca_key)?;
    save_pem(
        certs_dir,
        "client",
        &client_cert.pem(),
        &client_key.serialize_pem(),
    )?;

    let rogue_key = KeyPair::generate()?;
    let mut rogue_params = CertificateParams::new(Vec::<String>::new())?;
    rogue_params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ClientAuth];
    rogue_params
        .distinguished_name
        .push(DnType::CommonName, "rogue-client-99");
    let rogue_cert = rogue_params.self_signed(&rogue_key)?;
    save_pem(
        certs_dir,
        "rogue_client",
        &rogue_cert.pem(),
        &rogue_key.serialize_pem(),
    )?;

    println!("\n[DONE] Da sinh xong toan bo 4 cap chung chi!");
    Ok(())
}

// [M] Đọc danh sách chứng chỉ (.crt) từ file PEM sang chuẩn DER của rustls
fn load_certs(path: &str) -> Result<Vec<CertificateDer<'static>>, Box<dyn Error>> { // [M]
    let file = File::open(path)?; // [M] Mở file .crt
    let mut reader = BufReader::new(file); // [M] Bọc bộ đệm đọc
    let certs = rustls_pemfile::certs(&mut reader).collect::<Result<Vec<_>, _>>()?; // [M] Parse toàn bộ chứng chỉ trong file PEM
    Ok(certs) // [M] Trả về danh sách chứng chỉ dạng DER
}

// [M] Đọc khóa bí mật (.key) từ file PEM sang chuẩn PrivateKeyDer
fn load_private_key(path: &str) -> Result<PrivateKeyDer<'static>, Box<dyn Error>> { // [M]
    let file = File::open(path)?; // [M] Mở file .key
    let mut reader = BufReader::new(file); // [M] Bọc bộ đệm đọc
    let key = rustls_pemfile::private_key(&mut reader)? // [M] Parse khóa bí mật đầu tiên tìm thấy
        .ok_or_else(|| format!("Khong tim thay private key trong {path}"))?; // [M] Báo lỗi nếu file rỗng hoặc sai định dạng
    Ok(key) // [M] Trả về khóa bí mật
}

// [M] Nạp Root CA vào RootCertStore để dùng xác thực 2 chiều (Server xác thực Client và Client xác thực Server)
fn load_root_store(ca_path: &str) -> Result<RootCertStore, Box<dyn Error>> { // [M]
    let mut root_store = RootCertStore::empty(); // [M] Tạo kho chứng chỉ tin cậy trống (không dùng CA hệ điều hành)
    for cert in load_certs(ca_path)? { // [M] Duyệt chứng chỉ Root CA
        root_store.add(cert)?; // [M] Thêm Root CA vào kho tin cậy
    }
    Ok(root_store) // [M] Trả về kho CA
}

// [M] Chạy mTLS Echo Server: bắt buộc Client phải xuất trình chứng chỉ do Root CA ký
async fn run_server(addr: &str) -> Result<(), Box<dyn Error>> { // [M]
    let root_store = load_root_store("certs/ca.crt")?; // [M] Nạp Root CA để kiểm tra chứng chỉ Client
    let client_verifier = WebPkiClientVerifier::builder(Arc::new(root_store)).build()?; // [M] Tạo bộ xác thực Client bắt buộc (mTLS)

    let server_certs = load_certs("certs/server.crt")?; // [M] Nạp chứng chỉ của Server
    let server_key = load_private_key("certs/server.key")?; // [M] Nạp khóa bí mật của Server

    let server_config = ServerConfig::builder() // [M] Khởi tạo cấu hình TLS Server
        .with_client_cert_verifier(client_verifier) // [M] Bật mTLS: từ chối mọi Client không có chứng chỉ hợp lệ từ CA
        .with_single_cert(server_certs, server_key)?; // [M] Gắn chứng chỉ và khóa bí mật của Server

    let acceptor = TlsAcceptor::from(Arc::new(server_config)); // [M] Tạo TlsAcceptor dùng chung cho mọi kết nối đến
    let listener = TcpListener::bind(addr).await?; // [M] Mở cổng TCP lắng nghe
    println!("[mTLS SERVER] Dang lang nghe tai {addr} (Bat buoc Client Cert tu Root CA)"); // [M]

    loop { // [M] Vòng lặp chấp nhận kết nối
        let (tcp_stream, peer) = listener.accept().await?; // [M] Nhận kết nối TCP thô
        let acceptor = acceptor.clone(); // [M] Clone Arc trỏ tới cùng cấu hình TLS

        tokio::spawn(async move { // [M] Xử lý mỗi Client trên 1 task độc lập
            match acceptor.accept(tcp_stream).await { // [M] Thực hiện bắt tay TLS 1.3 + xác thực chứng chỉ Client
                Ok(mut tls_stream) => { // [M] Bắt tay thành công -> Client đã được xác thực hợp lệ
                    println!("[mTLS SERVER] Chap nhan Client hop le: {peer}"); // [M]
                    let mut buf = [0_u8; 1024]; // [M] Bộ đệm nhận dữ liệu
                    loop { // [M] Vòng lặp Echo dữ liệu đã giải mã
                        match tls_stream.read(&mut buf).await { // [M] Đọc dữ liệu từ luồng TLS
                            Ok(0) => break, // [M] Client đóng kết nối
                            Ok(n) => { // [M] Nhận được n byte dữ liệu sạch
                                let msg = String::from_utf8_lossy(&buf[..n]); // [M] Chuyển sang chuỗi để log
                                println!("[mTLS SERVER <- {peer}] {msg}"); // [M]
                                let reply = format!("[mTLS ECHO] {msg}"); // [M] Tạo chuỗi phản hồi
                                if let Err(e) = tls_stream.write_all(reply.as_bytes()).await { // [M] Mã hóa và gửi trả Client
                                    eprintln!("[mTLS SERVER ERR] Loi ghi toi {peer}: {e}"); // [M]
                                    break; // [M]
                                }
                            }
                            Err(e) => { // [M] Lỗi đọc luồng TLS
                                eprintln!("[mTLS SERVER ERR] Loi doc tu {peer}: {e}"); // [M]
                                break; // [M]
                            }
                        }
                    }
                    println!("[mTLS SERVER] Ngat ket noi: {peer}"); // [M]
                }
                Err(e) => { // [M] Bắt tay thất bại (ví dụ: Client giả mạo không qua CA)
                    eprintln!("[mTLS SERVER] TU CHOI ket noi tu {peer} -> {e}"); // [M]
                }
            }
        });
    }
}

// [M] Chạy mTLS Client với cặp chứng chỉ chỉ định (hợp lệ hoặc giả mạo)
async fn run_client(addr: &str, cert_path: &str, key_path: &str) -> Result<(), Box<dyn Error>> { // [M]
    let root_store = load_root_store("certs/ca.crt")?; // [M] Nạp Root CA để Client xác thực ngược lại Server
    let client_certs = load_certs(cert_path)?; // [M] Nạp chứng chỉ của Client
    let client_key = load_private_key(key_path)?; // [M] Nạp khóa bí mật của Client

    let client_config = ClientConfig::builder() // [M] Khởi tạo cấu hình TLS Client
        .with_root_certificates(root_store) // [M] Chỉ tin tưởng Server có chứng chỉ do Root CA ký
        .with_client_auth_cert(client_certs, client_key)?; // [M] Xuất trình chứng chỉ Client khi Server yêu cầu

    let connector = TlsConnector::from(Arc::new(client_config)); // [M] Tạo bộ bắt tay TLS phía Client
    let tcp_stream = TcpStream::connect(addr).await?; // [M] Mở kết nối TCP tới Server
    let server_name = ServerName::try_from("localhost")?; // [M] Tên miền dùng để đối chiếu với SAN trong server.crt

    println!("[mTLS CLIENT] Ket noi {addr} bang chung chi '{cert_path}'..."); // [M]
    let mut tls_stream = connector.connect(server_name, tcp_stream).await?; // [M] Thực hiện bắt tay mTLS
    println!("[mTLS CLIENT] Bat tay mTLS thanh cong!"); // [M]

    let payload = "Xin chao tu Client da xac thuc mTLS (TLS 1.3)!"; // [M] Dữ liệu gửi thử
    tls_stream.write_all(payload.as_bytes()).await?; // [M] Gửi dữ liệu đã mã hóa
    tls_stream.flush().await?; // [M] Đẩy toàn bộ bộ đệm xuống socket

    let mut buf = [0_u8; 1024]; // [M] Bộ đệm nhận phản hồi
    let n = tls_stream.read(&mut buf).await?; // [M] Chờ đọc phản hồi Echo từ Server
    println!("[mTLS CLIENT <-] {}", String::from_utf8_lossy(&buf[..n])); // [M] In phản hồi nhận được

    Ok(()) // [M]
}

#[tokio::main] // [M] Khởi chạy runtime bất đồng bộ tokio
async fn main() -> Result<(), Box<dyn Error>> { // [M] Chuyển main sang async
    let mode = env::args().nth(1).unwrap_or_else(|| "gen-certs".to_string()); // [M] Tham số 1: chế độ chạy
    let addr = env::args() // [M] Tham số 2: địa chỉ IP:Port (mặc định 127.0.0.1:7443)
        .nth(2)
        .unwrap_or_else(|| "127.0.0.1:7443".to_string());

    match mode.as_str() { // [M] Điều hướng theo chế độ
        "gen-certs" => generate_certs()?, // [M] Sinh lại bộ chứng chỉ nếu cần
        "server" => run_server(&addr).await?, // [M] Chạy mTLS Echo Server
        "client" => run_client(&addr, "certs/client.crt", "certs/client.key").await?, // [M] Chạy Client hợp lệ (CA ký)
        "rogue" => run_client(&addr, "certs/rogue_client.crt", "certs/rogue_client.key").await?, // [M] Chạy Client giả mạo (tự ký)
        _ => { // [M] In hướng dẫn sử dụng
            println!("Cach dung:");
            println!("  1) Sinh chung chi : cargo run -- gen-certs");
            println!("  2) Chay Server    : cargo run -- server [127.0.0.1:7443]");
            println!("  3) Client hop le  : cargo run -- client [127.0.0.1:7443]");
            println!("  4) Client gia mao : cargo run -- rogue [127.0.0.1:7443]");
        }
    }

    Ok(())
}

// 3. Chạy và kiểm tra cả 2 trường hợp (Hợp lệ vs Giả mạo)
// Terminal 1 (Chạy mTLS Server):
// cargo run -- server 127.0.0.1:7443
// Terminal 2 (Test 1 — Client hợp lệ): Bắt tay mTLS thành công và nhận về [mTLS ECHO] ...:
// cargo run -- client 127.0.0.1:7443
// Terminal 2 (Test 2 — Client giả mạo): Server lập tức in [mTLS SERVER] TU CHOI ket noi vì chứng chỉ không do Root CA ký:
// cargo run -- rogue 127.0.0.1:7443
// Sang Bước 3 (bước cuối của mtls-echo-proxy): nâng cấp Server thành mTLS TCP Reverse Proxy dùng tokio::io::copy_bidirectional để chuyển tiếp dữ liệu 2 chiều giữa Client (đã xác thực mTLS) và một Backend TCP nội bộ (chạy plaintext không cần TLS). Kèm thêm chế độ backend giả lập dịch vụ nội bộ để test đủ 3 chặng ngay trên máy.

use rcgen::{
    BasicConstraints, CertificateParams, DnType, ExtendedKeyUsagePurpose, IsCa, KeyPair,
    KeyUsagePurpose,
};
use std::env;
use std::error::Error;
use std::fs::{self, File};
use std::io::BufReader;
use std::path::Path;
use std::sync::Arc;
use tokio::io::{copy_bidirectional, AsyncReadExt, AsyncWriteExt}; // [M] Thêm copy_bidirectional để chuyển tiếp dữ liệu 2 chiều giữa luồng TLS và TCP Backend
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName};
use tokio_rustls::rustls::server::WebPkiClientVerifier;
use tokio_rustls::rustls::{ClientConfig, RootCertStore, ServerConfig};
use tokio_rustls::{TlsAcceptor, TlsConnector};

fn save_pem(dir: &Path, name: &str, cert_pem: &str, key_pem: &str) -> Result<(), Box<dyn Error>> {
    let cert_path = dir.join(format!("{name}.crt"));
    let key_path = dir.join(format!("{name}.key"));
    fs::write(&cert_path, cert_pem)?;
    fs::write(&key_path, key_pem)?;
    println!("  [OK] Da tao {} va {}", cert_path.display(), key_path.display());
    Ok(())
}

fn generate_certs() -> Result<(), Box<dyn Error>> {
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

fn load_certs(path: &str) -> Result<Vec<CertificateDer<'static>>, Box<dyn Error>> {
    let file = File::open(path)?;
    let mut reader = BufReader::new(file);
    let certs = rustls_pemfile::certs(&mut reader).collect::<Result<Vec<_>, _>>()?;
    Ok(certs)
}

fn load_private_key(path: &str) -> Result<PrivateKeyDer<'static>, Box<dyn Error>> {
    let file = File::open(path)?;
    let mut reader = BufReader::new(file);
    let key = rustls_pemfile::private_key(&mut reader)?
        .ok_or_else(|| format!("Khong tim thay private key trong {path}"))?;
    Ok(key)
}

fn load_root_store(ca_path: &str) -> Result<RootCertStore, Box<dyn Error>> {
    let mut root_store = RootCertStore::empty();
    for cert in load_certs(ca_path)? {
        root_store.add(cert)?;
    }
    Ok(root_store)
}

// [M] Dịch vụ Backend TCP nội bộ (không có TLS), giả lập DB/API đứng sau mTLS Proxy
async fn run_backend(addr: &str) -> Result<(), Box<dyn Error>> { // [M]
    let listener = TcpListener::bind(addr).await?; // [M] Mở cổng TCP nội bộ (mặc định 127.0.0.1:8080)
    println!("[BACKEND] Dich vu noi bo (plaintext TCP) dang chay tai {addr}"); // [M]

    loop { // [M] Chờ kết nối chuyển tiếp từ mTLS Proxy
        let (mut stream, peer) = listener.accept().await?; // [M] Chấp nhận kết nối từ Proxy
        tokio::spawn(async move { // [M] Xử lý độc lập từng phiên
            let mut buf = [0_u8; 1024]; // [M] Bộ đệm đọc dữ liệu
            loop { // [M] Vòng lặp nhận và phản hồi
                match stream.read(&mut buf).await { // [M] Đọc dữ liệu sạch đã được Proxy giải mã
                    Ok(0) => break, // [M] Proxy đóng kết nối
                    Ok(n) => { // [M] Nhận được n byte
                        let msg = String::from_utf8_lossy(&buf[..n]); // [M]
                        println!("[BACKEND <- {peer}] {msg}"); // [M]
                        let reply = format!("[BACKEND OK] Da xu ly: {msg}"); // [M] Phản hồi có dấu ấn của Backend
                        if let Err(e) = stream.write_all(reply.as_bytes()).await { // [M] Gửi trả về Proxy
                            eprintln!("[BACKEND ERR] {e}"); // [M]
                            break; // [M]
                        }
                    }
                    Err(e) => { // [M]
                        eprintln!("[BACKEND ERR] {e}"); // [M]
                        break; // [M]
                    }
                }
            }
        });
    }
}

// [M] Nâng cấp run_server thành mTLS TCP Reverse Proxy: xác thực Client -> nối tới Backend -> copy 2 chiều
async fn run_proxy(listen_addr: &str, backend_addr: &str) -> Result<(), Box<dyn Error>> { // [M]
    let root_store = load_root_store("certs/ca.crt")?;
    let client_verifier = WebPkiClientVerifier::builder(Arc::new(root_store)).build()?;

    let server_certs = load_certs("certs/server.crt")?;
    let server_key = load_private_key("certs/server.key")?;

    let server_config = ServerConfig::builder()
        .with_client_cert_verifier(client_verifier)
        .with_single_cert(server_certs, server_key)?;

    let acceptor = TlsAcceptor::from(Arc::new(server_config));
    let listener = TcpListener::bind(listen_addr).await?;
    println!(
        "[mTLS PROXY] Dang lang nghe {listen_addr} -> chuyen tiep toi Backend {backend_addr}" // [M] In rõ tuyến chuyển tiếp
    );

    loop {
        let (tcp_stream, peer) = listener.accept().await?;
        let acceptor = acceptor.clone();
        let target = backend_addr.to_string(); // [M] Clone địa chỉ Backend để chuyển vào task async

        tokio::spawn(async move {
            match acceptor.accept(tcp_stream).await {
                Ok(mut tls_stream) => {
                    println!("[mTLS PROXY] Xac thuc OK: {peer} -> dang noi toi Backend {target}"); // [M]
                    match TcpStream::connect(&target).await { // [M] Mở kết nối TCP nội bộ tới Backend
                        Ok(mut backend_stream) => { // [M] Kết nối Backend thành công
                            // [M] Bơm dữ liệu song công: Client(TLS) <-> Backend(TCP) cho tới khi 1 bên đóng
                            match copy_bidirectional(&mut tls_stream, &mut backend_stream).await { // [M]
                                Ok((c2b, b2c)) => { // [M] Trả về tổng số byte 2 chiều sau khi phiên kết thúc
                                    println!( // [M]
                                        "[mTLS PROXY] Dong phien {peer} | Client->Backend: {c2b} B | Backend->Client: {b2c} B"
                                    );
                                }
                                Err(e) => { // [M] Lỗi đường truyền trong quá trình chuyển tiếp
                                    eprintln!("[mTLS PROXY ERR] Loi copy_bidirectional ({peer}): {e}"); // [M]
                                }
                            }
                        }
                        Err(e) => { // [M] Backend chưa bật hoặc từ chối kết nối
                            eprintln!("[mTLS PROXY ERR] Khong noi duoc Backend {target}: {e}"); // [M]
                        }
                    }
                }
                Err(e) => {
                    eprintln!("[mTLS PROXY] TU CHOI ket noi tu {peer} -> {e}"); // [M] Chặn ngay Client giả mạo trước khi chạm tới Backend
                }
            }
        });
    }
}

async fn run_client(addr: &str, cert_path: &str, key_path: &str) -> Result<(), Box<dyn Error>> {
    let root_store = load_root_store("certs/ca.crt")?;
    let client_certs = load_certs(cert_path)?;
    let client_key = load_private_key(key_path)?;

    let client_config = ClientConfig::builder()
        .with_root_certificates(root_store)
        .with_client_auth_cert(client_certs, client_key)?;

    let connector = TlsConnector::from(Arc::new(client_config));
    let tcp_stream = TcpStream::connect(addr).await?;
    let server_name = ServerName::try_from("localhost")?;

    println!("[mTLS CLIENT] Ket noi {addr} bang chung chi '{cert_path}'...");
    let mut tls_stream = connector.connect(server_name, tcp_stream).await?;
    println!("[mTLS CLIENT] Bat tay mTLS thanh cong!");

    let payload = "Xin chao Backend noi bo qua mTLS Proxy!"; // [M] Cập nhật thông điệp gửi xuyên qua Proxy
    tls_stream.write_all(payload.as_bytes()).await?;
    tls_stream.flush().await?;

    let mut buf = [0_u8; 1024];
    let n = tls_stream.read(&mut buf).await?;
    println!("[mTLS CLIENT <-] {}", String::from_utf8_lossy(&buf[..n]));

    Ok(())
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = env::args().skip(1).collect(); // [M] Gom tham số dòng lệnh để hỗ trợ thêm địa chỉ Backend cho proxy
    let mode = args.first().map(String::as_str).unwrap_or("gen-certs"); // [M]

    match mode {
        "gen-certs" => generate_certs()?,
        "backend" => { // [M] Chạy dịch vụ Backend nội bộ (mặc định 127.0.0.1:8080)
            let addr = args.get(1).map(String::as_str).unwrap_or("127.0.0.1:8080"); // [M]
            run_backend(addr).await?; // [M]
        }
        "proxy" => { // [M] Chạy mTLS Reverse Proxy: lắng nghe cổng 7443, đẩy vào Backend 8080
            let listen = args.get(1).map(String::as_str).unwrap_or("127.0.0.1:7443"); // [M]
            let backend = args.get(2).map(String::as_str).unwrap_or("127.0.0.1:8080"); // [M]
            run_proxy(listen, backend).await?; // [M]
        }
        "client" => {
            let addr = args.get(1).map(String::as_str).unwrap_or("127.0.0.1:7443");
            run_client(addr, "certs/client.crt", "certs/client.key").await?;
        }
        "rogue" => {
            let addr = args.get(1).map(String::as_str).unwrap_or("127.0.0.1:7443");
            run_client(addr, "certs/rogue_client.crt", "certs/rogue_client.key").await?;
        }
        _ => {
            println!("Cach dung:");
            println!("  1) Sinh chung chi : cargo run -- gen-certs");
            println!("  2) Chay Backend   : cargo run -- backend [127.0.0.1:8080]"); // [M]
            println!("  3) Chay Proxy     : cargo run -- proxy [127.0.0.1:7443] [127.0.0.1:8080]"); // [M]
            println!("  4) Client hop le  : cargo run -- client [127.0.0.1:7443]");
            println!("  5) Client gia mao : cargo run -- rogue [127.0.0.1:7443]");
        }
    }

    Ok(())
}

// 2. Chạy kiểm thử đủ 3 chặng (Client --mTLS--> Proxy --TCP--> Backend)
// Terminal 1 (Backend nội bộ):
// cargo run -- backend 127.0.0.1:8080
// Terminal 2 (mTLS Reverse Proxy):
// cargo run -- proxy 127.0.0.1:7443 127.0.0.1:8080
// Terminal 3 (Client hợp lệ & Client giả mạo):
// # 1. Client hợp lệ -> xuyên qua Proxy vào tới Backend, nhận về "[BACKEND OK] Da xu ly: ..."
// cargo run -- client 127.0.0.1:7443

// # 2. Client giả mạo -> bị Proxy chặn đứng ngay tại cửa TLS, Backend không hề nhận được kết nối nào
// cargo run -- rogue 127.0.0.1:7443

use axum::{http::HeaderMap, routing::get, Router};
use rcgen::{
    BasicConstraints, CertificateParams, DnType, ExtendedKeyUsagePurpose, IsCa, KeyPair,
    KeyUsagePurpose, SanType, PKCS_ED25519,
};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName};
use rustls::server::WebPkiClientVerifier;
use rustls::{ClientConfig, RootCertStore, ServerConfig};
use std::env;
use std::error::Error;
use std::fs::{self, File};
use std::io::BufReader;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::Path;
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::{TlsAcceptor, TlsConnector};
use x509_parser::prelude::*;

const CERTS_DIR: &str = "mtls_certs";

// =========================================================================
// 1. GEN-CERTS: Sinh bộ chứng chỉ mTLS (Root CA + Server + 2 Client Cert)
// =========================================================================
fn cmd_gen_certs() -> Result<(), Box<dyn Error>> {
    fs::create_dir_all(CERTS_DIR)?;
    let out = Path::new(CERTS_DIR);

    // 1. Root CA
    let ca_key = KeyPair::generate_for(&PKCS_ED25519)?;
    let mut ca_params = CertificateParams::default();
    ca_params
        .distinguished_name
        .push(DnType::CommonName, "ZeroTrust Internal Root CA");
    ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    ca_params.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
    let ca_cert = ca_params.self_signed(&ca_key)?;

    fs::write(out.join("ca.pem"), ca_cert.pem())?;

    // 2. Server Cert (cho mTLS Proxy tại localhost / 127.0.0.1)
    let srv_key = KeyPair::generate_for(&PKCS_ED25519)?;
    let mut srv_params = CertificateParams::default();
    srv_params
        .distinguished_name
        .push(DnType::CommonName, "localhost");
    srv_params.is_ca = IsCa::NoCa;
    srv_params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    srv_params.subject_alt_names = vec![
        SanType::DnsName("localhost".try_into()?),
        SanType::IpAddress(IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1))),
    ];
    let srv_cert = srv_params.signed_by(&srv_key, &ca_cert, &ca_key)?;

    fs::write(out.join("server.pem"), srv_cert.pem())?;
    fs::write(out.join("server.key"), srv_key.serialize_pem())?;

    // 3. Sinh 2 Client Cert khác nhau (admin-service & guest-service) do cùng CA ký
    for client_cn in ["admin-service", "guest-service"] {
        let cli_key = KeyPair::generate_for(&PKCS_ED25519)?;
        let mut cli_params = CertificateParams::default();
        cli_params
            .distinguished_name
            .push(DnType::CommonName, client_cn);
        cli_params.is_ca = IsCa::NoCa;
        cli_params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ClientAuth];
        let cli_cert = cli_params.signed_by(&cli_key, &ca_cert, &ca_key)?;

        fs::write(out.join(format!("{client_cn}.pem")), cli_cert.pem())?;
        fs::write(out.join(format!("{client_cn}.key")), cli_key.serialize_pem())?;
    }

    println!("[GEN-CERTS OK] Da tao bo chung chi mTLS tai ./{CERTS_DIR}/:");
    println!("  - ca.pem (Trust Anchor)");
    println!("  - server.pem / server.key");
    println!("  - admin-service.pem / admin-service.key");
    println!("  - guest-service.pem / guest-service.key");
    Ok(())
}

// Các hàm tiện ích đọc chứng chỉ và khóa bí mật PEM cho rustls
fn load_certs(path: &Path) -> Result<Vec<CertificateDer<'static>>, Box<dyn Error>> {
    let mut reader = BufReader::new(File::open(path)?);
    let certs = rustls_pemfile::certs(&mut reader).collect::<Result<Vec<_>, _>>()?;
    Ok(certs)
}

fn load_private_key(path: &Path) -> Result<PrivateKeyDer<'static>, Box<dyn Error>> {
    let mut reader = BufReader::new(File::open(path)?);
    let key = rustls_pemfile::private_key(&mut reader)?
        .ok_or_else(|| format!("Khong tim thay private key trong {}", path.display()))?;
    Ok(key)
}

// Trích xuất Common Name (CN) từ chứng chỉ X.509 của Client sau khi bắt tay mTLS thành công
fn extract_client_cn(cert_der: &[u8]) -> String {
    if let Ok((_, cert)) = X509Certificate::from_der(cert_der) {
        if let Some(cn) = cert.subject().iter_common_name().next() {
            if let Ok(s) = cn.as_str() {
                return s.to_string();
            }
        }
    }
    "unknown".to_string()
}

// =========================================================================
// 2. BACKEND AXUM (Chạy nội bộ trên 127.0.0.1:18080, đọc ngữ cảnh X-Client-CN)
// =========================================================================
async fn backend_whoami(headers: HeaderMap) -> String {
    let cn = headers
        .get("x-client-cn")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("anonymous");
    format!("[BACKEND OK] Xin chao '{cn}'! Ban da vuot qua xac thuc mTLS Zero-Trust.\n")
}

async fn run_backend(addr: SocketAddr) -> Result<(), Box<dyn Error>> {
    let app = Router::new()
        .route("/", get(backend_whoami))
        .route("/whoami", get(backend_whoami))
        .route("/admin/status", get(backend_whoami));

    let listener = TcpListener::bind(addr).await?;
    println!("[BACKEND AXUM] Dang lang nghe noi bo tai http://{addr}\n");
    axum::serve(listener, app).await?;
    Ok(())
}

// =========================================================================
// 3. MTLS ZERO-TRUST PROXY (Lắng nghe TLS 1.3 mTLS tại 127.0.0.1:18443)
// =========================================================================
async fn run_proxy(
    listen_addr: SocketAddr,
    backend_addr: SocketAddr,
) -> Result<(), Box<dyn Error>> {
    let dir = Path::new(CERTS_DIR);
    let provider = Arc::new(rustls::crypto::ring::default_provider());

    // Nạp Root CA vào RootCertStore để bắt buộc xác minh chứng chỉ của Client
    let mut root_store = RootCertStore::empty();
    for cert in load_certs(&dir.join("ca.pem"))? {
        root_store.add(cert)?;
    }

    // WebPkiClientVerifier: từ chối ngay ở tầng TLS handshake nếu Client không có cert hợp lệ
    let client_verifier = WebPkiClientVerifier::builder_with_provider(
        Arc::new(root_store),
        Arc::clone(&provider),
    )
    .build()?;

    let server_certs = load_certs(&dir.join("server.pem"))?;
    let server_key = load_private_key(&dir.join("server.key"))?;

    let server_config = ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .with_client_cert_verifier(client_verifier)
        .with_single_cert(server_certs, server_key)?;

    let acceptor = TlsAcceptor::from(Arc::new(server_config));
    let listener = TcpListener::bind(listen_addr).await?;
    println!("[MTLS PROXY] Dang lang nghe tai https://{listen_addr} -> backend http://{backend_addr}");
    println!("  Che do: BAT BUOC chung chi Client (mTLS Zero-Trust)\n");

    loop {
        let (tcp_stream, peer) = listener.accept().await?;
        let acceptor = acceptor.clone();

        tokio::spawn(async move {
            // Thực hiện bắt tay mTLS; nếu Client không gửi cert hoặc sai CA sẽ báo lỗi tại đây
            let mut tls_stream = match acceptor.accept(tcp_stream).await {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("[MTLS REJECT <- {peer}] Tu choi bat tay TLS: {e}");
                    return;
                }
            };

            // Trích xuất danh tính CN từ chứng chỉ Client đã được xác minh mật mã
            let client_cn = tls_stream
                .get_ref()
                .1
                .peer_certificates()
                .and_then(|certs| certs.first())
                .map(|c| extract_client_cn(c.as_ref()))
                .unwrap_or_else(|| "unknown".to_string());

            println!("[MTLS ACCEPT <- {peer}] Client CN='{client_cn}'");

            // Đọc HTTP/1.1 request từ Client qua kênh đã giải mã TLS
            let mut req_buf = vec![0u8; 8192];
            let Ok(n) = tls_stream.read(&mut req_buf).await else {
                return;
            };
            if n == 0 {
                return;
            }

            let req_text = String::from_utf8_lossy(&req_buf[..n]);
            // Tiêm header X-Client-CN vào trước phần thân HTTP (trước "\r\n\r\n")
            let forwarded = if let Some((head, body)) = req_text.split_once("\r\n\r\n") {
                format!("{head}\r\nX-Client-CN: {client_cn}\r\nConnection: close\r\n\r\n{body}")
            } else {
                req_text.to_string()
            };

            // Chuyển tiếp sang Backend nội bộ và trả nguyên phản hồi về cho Client
            match TcpStream::connect(backend_addr).await {
                Ok(mut backend) => {
                    if backend.write_all(forwarded.as_bytes()).await.is_ok() {
                        let mut resp_buf = Vec::new();
                        if backend.read_to_end(&mut resp_buf).await.is_ok() {
                            let _ = tls_stream.write_all(&resp_buf).await;
                            let _ = tls_stream.shutdown().await;
                        }
                    }
                }
                Err(e) => {
                    let err_resp = format!(
                        "HTTP/1.1 502 Bad Gateway\r\nContent-Type: text/plain\r\n\r\nBackend offline: {e}\n"
                    );
                    let _ = tls_stream.write_all(err_resp.as_bytes()).await;
                }
            }
        });
    }
}

// =========================================================================
// 4. MTLS TEST CLIENT (Gửi request kèm chứng chỉ Client tới Proxy)
// =========================================================================
async fn run_client(
    proxy_addr: SocketAddr,
    client_name: &str,
    path: &str,
) -> Result<(), Box<dyn Error>> {
    let dir = Path::new(CERTS_DIR);
    let provider = Arc::new(rustls::crypto::ring::default_provider());

    let mut root_store = RootCertStore::empty();
    for cert in load_certs(&dir.join("ca.pem"))? {
        root_store.add(cert)?;
    }

    let client_config = if client_name == "none" {
        // Chế độ test không gửi chứng chỉ Client -> Proxy phải từ chối!
        ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()?
            .with_root_certificates(root_store)
            .with_no_client_auth()
    } else {
        let cli_certs = load_certs(&dir.join(format!("{client_name}.pem")))?;
        let cli_key = load_private_key(&dir.join(format!("{client_name}.key")))?;
        ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()?
            .with_root_certificates(root_store)
            .with_client_auth_cert(cli_certs, cli_key)?
    };

    let connector = TlsConnector::from(Arc::new(client_config));
    let tcp = TcpStream::connect(proxy_addr).await?;
    let server_name = ServerName::try_from("localhost")?;
    let mut tls = connector.connect(server_name, tcp).await?;

    let http_req = format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
    tls.write_all(http_req.as_bytes()).await?;

    let mut resp = Vec::new();
    tls.read_to_end(&mut resp).await?;
    println!(
        "[CLIENT '{client_name}' -> {path}]\n{}",
        String::from_utf8_lossy(&resp)
    );
    Ok(())
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = env::args().skip(1).collect();
    let mode = args.first().map(String::as_str).unwrap_or("help");

    let proxy_addr: SocketAddr = "127.0.0.1:18443".parse()?;
    let backend_addr: SocketAddr = "127.0.0.1:18080".parse()?;

    match mode {
        "gen-certs" => cmd_gen_certs()?,
        "backend" => run_backend(backend_addr).await?,
        "proxy" => run_proxy(proxy_addr, backend_addr).await?,
        "client" => {
            let cli_name = args.get(1).map(String::as_str).unwrap_or("admin-service");
            let path = args.get(2).map(String::as_str).unwrap_or("/whoami");
            run_client(proxy_addr, cli_name, path).await?;
        }
        _ => {
            println!("mtls-zero-trust-proxy - Reverse Proxy bat buoc mTLS (rustls + axum)");
            println!("Cach dung:");
            println!("  1) Sinh chung chi : cargo run -- gen-certs");
            println!("  2) Chay Backend   : cargo run -- backend");
            println!("  3) Chay mTLS Proxy: cargo run -- proxy");
            println!("  4) Test Client    : cargo run -- client <admin-service|guest-service|none> [/whoami]");
        }
    }
    Ok(())
}


// 4. Chạy và kiểm tra trên 3 cửa sổ PowerShell
// Bước chuẩn bị (chạy 1 lần):
// cargo run -- gen-certs
// Terminal 1 (Chạy Backend axum nội bộ tại 8080):
// cargo run -- backend
// Terminal 2 (Chạy mTLS Zero-Trust Proxy tại 8443):
// cargo run -- proxy
// Terminal 3 (Test gọi có chứng chỉ hợp lệ vs không có chứng chỉ):
// # 1. Gọi bằng chứng chỉ admin-service -> thành công, Backend nhận đúng X-Client-CN: admin-service
// cargo run -- client admin-service /whoami

// # 2. Gọi không mang chứng chỉ Client -> bị từ chối ngay ở tầng TLS handshake!
// cargo run -- client none /whoami

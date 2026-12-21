use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, DigitallySignedStruct, Error as TlsError, SignatureScheme};
use socket2::{Domain, Protocol, Socket, Type};
use std::env;
use std::error::Error;
use std::net::{IpAddr, SocketAddr, ToSocketAddrs};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::Semaphore;
use tokio::time::timeout;
use tokio_rustls::TlsConnector;
use x509_parser::prelude::*;

// =========================================================================
// 1. AUDIT VERIFIER: Chấp nhận cả chứng chỉ tự ký trong lab để đọc thông tin TLS
//    (Chỉ dùng cho công cụ kiểm toán thụ động, KHÔNG dùng cho client kết nối thật)
// =========================================================================
#[derive(Debug)]
struct AuditCertVerifier;

impl ServerCertVerifier for AuditCertVerifier {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, TlsError> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn verify_tls13_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        vec![
            SignatureScheme::RSA_PKCS1_SHA256,
            SignatureScheme::RSA_PKCS1_SHA384,
            SignatureScheme::RSA_PKCS1_SHA512,
            SignatureScheme::ECDSA_NISTP256_SHA256,
            SignatureScheme::ECDSA_NISTP384_SHA384,
            SignatureScheme::RSA_PSS_SHA256,
            SignatureScheme::RSA_PSS_SHA384,
            SignatureScheme::RSA_PSS_SHA512,
            SignatureScheme::ED25519,
        ]
    }
}

// =========================================================================
// 2. KẾT NỐI TCP TẦNG THẤP BẰNG SOCKET2 + TIMEOUT
// =========================================================================
async fn connect_tcp_socket2(
    addr: SocketAddr,
    connect_timeout: Duration,
) -> Result<TcpStream, Box<dyn Error + Send + Sync>> {
    let domain = match addr {
        SocketAddr::V4(_) => Domain::IPV4,
        SocketAddr::V6(_) => Domain::IPV6,
    };

    let socket = Socket::new(domain, Type::STREAM, Some(Protocol::TCP))?;
    socket.set_nonblocking(true)?;
    socket.set_nodelay(true)?;

    // Khởi tạo kết nối non-blocking; trên Windows/Linux sẽ trả về WouldBlock/InProgress
    let _ = socket.connect(&addr.into());

    let std_stream: std::net::TcpStream = socket.into();
    let stream = TcpStream::from_std(std_stream)?;

    // Chờ socket sẵn sàng ghi (handshake TCP 3 bước hoàn tất) trong giới hạn timeout
    timeout(connect_timeout, stream.writable()).await??;
    if let Some(err) = stream.take_error()? {
        return Err(err.into());
    }

    Ok(stream)
}

// =========================================================================
// 3. ĐỌC BANNER DỊCH VỤ (THỤ ĐỘNG HOẶC GỬI HTTP HEAD)
// =========================================================================
async fn grab_banner(addr: SocketAddr, host: &str, timeout_ms: u64) -> Option<String> {
    let mut stream = connect_tcp_socket2(addr, Duration::from_millis(timeout_ms))
        .await
        .ok()?;
    let mut buf = [0u8; 512];

    // Thử đọc banner thụ động trước (SSH, SMTP, FTP, POP3 thường tự gửi ngay khi kết nối)
    if let Ok(Ok(n)) = timeout(Duration::from_millis(450), stream.read(&mut buf)).await {
        if n > 0 {
            return Some(clean_banner(&buf[..n]));
        }
    }

    // Nếu không có banner thụ động -> gửi thử HTTP HEAD để lấy dòng trạng thái / Server header
    let probe = format!("HEAD / HTTP/1.0\r\nHost: {host}\r\nUser-Agent: RustSec-Auditor\r\n\r\n");
    if stream.write_all(probe.as_bytes()).await.is_ok() {
        if let Ok(Ok(n)) = timeout(Duration::from_millis(500), stream.read(&mut buf)).await {
            if n > 0 {
                return Some(clean_banner(&buf[..n]));
            }
        }
    }
    None
}

fn clean_banner(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let first_lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .take(2)
        .collect();
    let joined = first_lines.join(" | ");
    if joined.len() > 120 {
        format!("{}...", &joined[..120])
    } else {
        joined
    }
}

// =========================================================================
// 4. KIỂM TOÁN TLS: LẤY PHIÊN BẢN TLS, CIPHER SUITE & CHỨNG CHỈ X.509
// =========================================================================
fn build_tls_connector() -> Result<TlsConnector, Box<dyn Error>> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(AuditCertVerifier))
        .with_no_client_auth();
    Ok(TlsConnector::from(Arc::new(config)))
}

async fn audit_tls(
    addr: SocketAddr,
    host: &str,
    connector: &TlsConnector,
    timeout_ms: u64,
) -> Option<String> {
    let tcp = connect_tcp_socket2(addr, Duration::from_millis(timeout_ms))
        .await
        .ok()?;

    let server_name = ServerName::try_from(host.to_string())
        .or_else(|_| ServerName::try_from(addr.ip()))
        .ok()?;

    let tls = timeout(
        Duration::from_millis(timeout_ms + 500),
        connector.connect(server_name, tcp),
    )
    .await
    .ok()?
    .ok()?;

    let (_, conn) = tls.get_ref();
    let version = conn
        .protocol_version()
        .map(|v| format!("{v:?}"))
        .unwrap_or_else(|| "Unknown".to_string());
    let cipher = conn
        .negotiated_cipher_suite()
        .map(|c| format!("{:?}", c.suite()))
        .unwrap_or_else(|| "Unknown".to_string());

    let cert_summary = conn
        .peer_certificates()
        .and_then(|certs| certs.first())
        .and_then(|c| X509Certificate::from_der(c.as_ref()).ok())
        .map(|(_, cert)| {
            let valid = if cert.validity().is_valid() {
                "valid"
            } else {
                "EXPIRED"
            };
            format!(
                "Subject='{}' | Issuer='{}' | NotAfter={} ({})",
                cert.subject(),
                cert.issuer(),
                cert.validity().not_after,
                valid
            )
        })
        .unwrap_or_else(|| "NoCert".to_string());

    Some(format!("{version} ({cipher}) | {cert_summary}"))
}

// Parse danh sách cổng dạng "22,80,443,8000-8010"
fn parse_ports(spec: &str) -> Result<Vec<u16>, Box<dyn Error>> {
    let mut ports = Vec::new();
    for part in spec.split(',') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        if let Some((start, end)) = part.split_once('-') {
            let s: u16 = start.trim().parse()?;
            let e: u16 = end.trim().parse()?;
            if s == 0 || e < s {
                return Err(format!("Dai cong khong hop le: '{part}'").into());
            }
            ports.extend(s..=e);
        } else {
            let p: u16 = part.parse()?;
            if p > 0 {
                ports.push(p);
            }
        }
    }
    ports.sort_unstable();
    ports.dedup();
    Ok(ports)
}

fn is_likely_tls_port(port: u16) -> bool {
    matches!(port, 443 | 465 | 636 | 993 | 995 | 8443 | 18443)
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() || args[0] == "help" || args[0] == "--help" {
        println!("async-service-auditor - Kiem ke cong TCP bat dong bo, Banner & TLS");
        println!("Cach dung:");
        println!("  cargo run -- <host_hoac_ip> [ports] [max_concurrency] [timeout_ms]");
        println!("Vi du:");
        println!("  cargo run -- 127.0.0.1 22,80,443,18080,18443 50 500");
        println!("  cargo run -- localhost 1-1024 100 300");
        return Ok(());
    }

    let host = args[0].clone();
    let port_spec = args
        .get(1)
        .map(String::as_str)
        .unwrap_or("22,80,443,3306,5432,6379,8080,8443,18080,18443");
    let concurrency: usize = args
        .get(2)
        .and_then(|s| s.parse().ok())
        .unwrap_or(64)
        .clamp(1, 500);
    let timeout_ms: u64 = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(500);

    let ip: IpAddr = format!("{host}:0")
        .to_socket_addrs()?
        .next()
        .ok_or_else(|| format!("Khong phan giai duoc host '{host}'"))?
        .ip();

    let ports = parse_ports(port_spec)?;
    let semaphore = Arc::new(Semaphore::new(concurrency));
    let tls_connector = Arc::new(build_tls_connector()?);

    println!(
        "[AUDITOR] Muc tieu: {host} ({ip}) | {} cong | concurrency={concurrency} | timeout={timeout_ms}ms\n",
        ports.len()
    );

    let mut handles = Vec::with_capacity(ports.len());
    for port in ports {
        let sem = Arc::clone(&semaphore);
        let tls_conn = Arc::clone(&tls_connector);
        let host_clone = host.clone();

        handles.push(tokio::spawn(async move {
            let _permit = sem.acquire_owned().await.ok()?;
            let addr = SocketAddr::new(ip, port);

            // Bước 1: Thử kết nối TCP bằng socket2 + timeout
            connect_tcp_socket2(addr, Duration::from_millis(timeout_ms))
                .await
                .ok()?;

            // Bước 2: Nếu là cổng TLS phổ biến -> ưu tiên kiểm toán TLS trước
            let tls_info = if is_likely_tls_port(port) {
                audit_tls(addr, &host_clone, &tls_conn, timeout_ms).await
            } else {
                None
            };

            // Bước 3: Nếu không phải TLS -> lấy banner dịch vụ (thụ động hoặc HTTP HEAD)
            let banner = if tls_info.is_none() {
                grab_banner(addr, &host_clone, timeout_ms).await
            } else {
                None
            };

            Some((port, banner, tls_info))
        }));
    }

    let mut open_results = Vec::new();
    for h in handles {
        if let Ok(Some(res)) = h.await {
            open_results.push(res);
        }
    }
    open_results.sort_by_key(|(port, _, _)| *port);

    if open_results.is_empty() {
        println!("Khong phat hien cong TCP nao dang mo trong dai da chon.");
    } else {
        for (port, banner, tls_info) in &open_results {
            println!("  [OPEN] TCP/{port}");
            if let Some(b) = banner {
                println!("         Banner : {b}");
            }
            if let Some(t) = tls_info {
                println!("         TLS    : {t}");
            }
        }
        println!("\n[TONG KET] Phat hien {} cong dang mo.", open_results.len());
    }

    Ok(())
}


// 4. Chạy và kiểm tra trên PowerShell
// # 1. Kiểm kê nhanh các cổng phổ biến trên máy cục bộ (localhost)
// cargo run -- 127.0.0.1 22,80,135,443,445,3306,8080,18080,18443 50 400

// # 2. Kiểm toán TLS (phiên bản TLS 1.3, cipher suite, chứng chỉ X.509) của 1 host HTTPS
// cargo run -- example.com 80,443 10 1500

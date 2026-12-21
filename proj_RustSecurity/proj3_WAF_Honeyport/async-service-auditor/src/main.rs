// Sang Bước 2 (bước cuối của async-service-auditor): bổ sung báo cáo kiểm kê JSON (--json), đánh giá cảnh báo cấu hình yếu (cổng quản trị/CSDL mở trần không mã hóa, chứng chỉ hết hạn hoặc tự ký, phiên bản TLS cũ) và hỗ trợ quét dải CIDR nhỏ trong mạng lab (vd: 192.168.1.0/29, giới hạn tối đa /24).

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, DigitallySignedStruct, Error as TlsError, SignatureScheme};
use serde::Serialize; // [M]
use socket2::{Domain, Protocol, Socket, Type};
use std::env;
use std::error::Error;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, ToSocketAddrs};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::Semaphore;
use tokio::time::timeout;
use tokio_rustls::TlsConnector;
use x509_parser::prelude::*;

// =========================================================================
// [M] CẤU TRÚC DỮ LIỆU BÁO CÁO KIỂM KÊ (JSON & CONSOLE)
// =========================================================================
#[derive(Debug, Serialize)]
struct TlsAudit {
    version: String,
    cipher_suite: String,
    subject: String,
    issuer: String,
    not_after: String,
    expired: bool,
    self_signed: bool,
}

#[derive(Debug, Serialize)]
struct PortAudit {
    ip: String,
    port: u16,
    banner: Option<String>,
    tls: Option<TlsAudit>,
    findings: Vec<String>,
}

#[derive(Debug, Serialize)]
struct AuditReport {
    target: String,
    hosts_scanned: usize,
    ports_per_host: usize,
    open_services: Vec<PortAudit>,
}

// =========================================================================
// 1. AUDIT VERIFIER: Chấp nhận cả chứng chỉ tự ký trong lab để đọc thông tin TLS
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
    let _ = socket.connect(&addr.into());

    let std_stream: std::net::TcpStream = socket.into();
    let stream = TcpStream::from_std(std_stream)?;

    timeout(connect_timeout, stream.writable()).await??;
    if let Some(err) = stream.take_error()? {
        return Err(err.into());
    }
    Ok(stream)
}

// =========================================================================
// 3. ĐỌC BANNER DỊCH VỤ & KIỂM TOÁN TLS
// =========================================================================
async fn grab_banner(addr: SocketAddr, host: &str, timeout_ms: u64) -> Option<String> {
    let mut stream = connect_tcp_socket2(addr, Duration::from_millis(timeout_ms))
        .await
        .ok()?;
    let mut buf = [0u8; 512];

    if let Ok(Ok(n)) = timeout(Duration::from_millis(450), stream.read(&mut buf)).await {
        if n > 0 {
            return Some(clean_banner(&buf[..n]));
        }
    }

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
) -> Option<TlsAudit> {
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
    let cipher_suite = conn
        .negotiated_cipher_suite()
        .map(|c| format!("{:?}", c.suite()))
        .unwrap_or_else(|| "Unknown".to_string());

    let (subject, issuer, not_after, expired, self_signed) = conn
        .peer_certificates()
        .and_then(|certs| certs.first())
        .and_then(|c| X509Certificate::from_der(c.as_ref()).ok())
        .map(|(_, cert)| {
            let subj = cert.subject().to_string();
            let iss = cert.issuer().to_string();
            let exp = !cert.validity().is_valid();
            let ss = subj == iss;
            (subj, iss, cert.validity().not_after.to_string(), exp, ss)
        })
        .unwrap_or_else(|| {
            (
                "NoCert".into(),
                "NoCert".into(),
                "Unknown".into(),
                false,
                false,
            )
        });

    Some(TlsAudit {
        version,
        cipher_suite,
        subject,
        issuer,
        not_after,
        expired,
        self_signed,
    })
}

// =========================================================================
// 4. [M] ĐÁNH GIÁ CẤU HÌNH YẾU (SECURITY FINDINGS) & PHÂN GIẢI CIDR
// =========================================================================
fn evaluate_findings(port: u16, tls: Option<&TlsAudit>) -> Vec<String> {
    let mut findings = Vec::new();

    // Cảnh báo các dịch vụ quản trị / CSDL nhạy cảm mở trần không mã hóa
    match port {
        21 => findings.push("WARN: FTP (TCP/21) truyen thong tin dang nhap khong ma hoa".into()),
        23 => findings.push("HIGH: Telnet (TCP/23) khong ma hoa -> nen chuyen sang SSH".into()),
        80 => findings.push("INFO: HTTP (TCP/80) khong ma hoa -> nen redirect sang HTTPS".into()),
        3306 | 5432 | 6379 => findings.push(format!(
            "WARN: Cong CSDL/Cache (TCP/{port}) dang mo -> chi nen bind localhost hoac VPN"
        )),
        _ => {}
    }

    // Cảnh báo cấu hình TLS yếu hoặc chứng chỉ có vấn đề
    if let Some(t) = tls {
        if t.expired {
            findings.push("HIGH: Chung chi TLS da HET HAN (EXPIRED)".into());
        }
        if t.self_signed {
            findings.push("INFO: Chung chi TLS tu ky (Self-Signed)".into());
        }
        if !t.version.contains("TLSv1_3") {
            findings.push(format!(
                "WARN: Phien ban TLS cu ({}) -> khuyen nghi bat TLS 1.3",
                t.version
            ));
        }
    }

    findings
}

// [M] Hỗ trợ 1 host/IP đơn lẻ hoặc dải CIDR IPv4 nhỏ trong lab (tối đa /24)
fn parse_targets(target: &str) -> Result<Vec<(String, IpAddr)>, Box<dyn Error>> {
    if let Some((ip_str, prefix_str)) = target.split_once('/') {
        let base_ip: Ipv4Addr = ip_str.parse()?;
        let prefix: u32 = prefix_str.parse()?;
        if !(24..=32).contains(&prefix) {
            return Err("Chi ho tro dai CIDR lab tu /24 den /32 (toi da 256 IP)".into());
        }
        let mask = if prefix == 0 {
            0
        } else {
            !0u32 << (32 - prefix)
        };
        let network = u32::from(base_ip) & mask;
        let count = 1u32 << (32 - prefix);

        let mut list = Vec::with_capacity(count as usize);
        for offset in 0..count {
            let ip = Ipv4Addr::from(network + offset);
            list.push((ip.to_string(), IpAddr::V4(ip)));
        }
        return Ok(list);
    }

    let ip: IpAddr = format!("{target}:0")
        .to_socket_addrs()?
        .next()
        .ok_or_else(|| format!("Khong phan giai duoc host '{target}'"))?
        .ip();
    Ok(vec![(target.to_string(), ip)])
}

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
    let raw_args: Vec<String> = env::args().skip(1).collect();
    let json_mode = raw_args.iter().any(|a| a == "--json"); // [M]
    let args: Vec<String> = raw_args.into_iter().filter(|a| a != "--json").collect();

    if args.is_empty() || args[0] == "help" || args[0] == "--help" {
        println!("async-service-auditor v2 - Kiem ke TCP/CIDR, Banner, TLS & Bao cao JSON");
        println!("Cach dung:");
        println!("  cargo run -- <host|ip|cidr> [ports] [concurrency] [timeout_ms] [--json]");
        println!("Vi du:");
        println!("  cargo run -- 127.0.0.1 22,80,443,18080,18443 50 400");
        println!("  cargo run -- example.com 80,443 10 1500 --json");
        println!("  cargo run -- 127.0.0.1/30 80,443,18080 32 300");
        return Ok(());
    }

    let target_spec = args[0].clone();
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

    let targets = parse_targets(&target_spec)?;
    let ports = parse_ports(port_spec)?;
    let semaphore = Arc::new(Semaphore::new(concurrency));
    let tls_connector = Arc::new(build_tls_connector()?);

    if !json_mode {
        println!(
            "[AUDITOR] Muc tieu: {target_spec} ({} host x {} cong) | concurrency={concurrency} | timeout={timeout_ms}ms\n",
            targets.len(),
            ports.len()
        );
    }

    let mut handles = Vec::with_capacity(targets.len() * ports.len());
    for (host_label, ip) in &targets {
        for &port in &ports {
            let sem = Arc::clone(&semaphore);
            let tls_conn = Arc::clone(&tls_connector);
            let host_clone = host_label.clone();
            let ip_copy = *ip;

            handles.push(tokio::spawn(async move {
                let _permit = sem.acquire_owned().await.ok()?;
                let addr = SocketAddr::new(ip_copy, port);

                connect_tcp_socket2(addr, Duration::from_millis(timeout_ms))
                    .await
                    .ok()?;

                let tls = if is_likely_tls_port(port) {
                    audit_tls(addr, &host_clone, &tls_conn, timeout_ms).await
                } else {
                    None
                };

                let banner = if tls.is_none() {
                    grab_banner(addr, &host_clone, timeout_ms).await
                } else {
                    None
                };

                let findings = evaluate_findings(port, tls.as_ref());

                Some(PortAudit {
                    ip: ip_copy.to_string(),
                    port,
                    banner,
                    tls,
                    findings,
                })
            }));
        }
    }

    let mut open_services = Vec::new();
    for h in handles {
        if let Ok(Some(res)) = h.await {
            open_services.push(res);
        }
    }
    open_services.sort_by(|a, b| a.ip.cmp(&b.ip).then(a.port.cmp(&b.port)));

    if json_mode {
        let report = AuditReport {
            target: target_spec,
            hosts_scanned: targets.len(),
            ports_per_host: ports.len(),
            open_services,
        };
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else if open_services.is_empty() {
        println!("Khong phat hien cong TCP nao dang mo.");
    } else {
        for svc in &open_services {
            println!("  [OPEN] {}:{}", svc.ip, svc.port);
            if let Some(b) = &svc.banner {
                println!("         Banner   : {b}");
            }
            if let Some(t) = &svc.tls {
                println!(
                    "         TLS      : {} ({}) | Subject='{}' | NotAfter={}",
                    t.version, t.cipher_suite, t.subject, t.not_after
                );
            }
            for f in &svc.findings {
                println!("         Finding  : {f}");
            }
        }
        println!("\n[TONG KET] Phat hien {} dich vu dang mo.", open_services.len());
    }

    Ok(())
}

// 3. Chạy và kiểm chứng trên PowerShell
// # 1. Xuất báo cáo JSON đầy đủ (kèm đánh giá cấu hình yếu) cho example.com
// cargo run -- example.com 80,443 10 1500 --json

// # 2. Quét thử 1 dải CIDR nhỏ trong mạng nội bộ (/30 = 4 IP)
// cargo run -- 127.0.0.1/30 80,443,18080,18443 32 300

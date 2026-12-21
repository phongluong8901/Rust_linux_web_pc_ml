// Sang Bước 2 (bước cuối của mtls-zero-trust-proxy): nâng cấp Proxy lên đúng mô hình Zero-Trust với 4 cơ chế thực chiến (giữ nguyên cổng 18443 / 18080 và builder_with_provider để không còn lỗi 10013 hay warning deprecated):
// RBAC ngay tại Proxy theo CN / SAN: chỉ cho admin-service (role=admin) gọi /admin hoặc /admin/*, chặn guest-service bằng 403 Forbidden (có chuẩn hóa URL/percent-decode để chống bypass kiểu /admin/../whoami hay /%61dmin/status).
// Chống giả mạo Header (Anti-Spoofing): xóa sạch mọi header X-Client-CN, X-Client-Role, X-Client-Serial, X-Client-SAN do client tự gửi lên trước khi tiêm giá trị thật trích xuất từ chứng chỉ mTLS.
// Danh sách thu hồi chứng chỉ (CRL / Serial Blacklist): đọc trực tiếp mtls_certs/revoked.txt theo từng kết nối — thu hồi là có hiệu lực ngay, không cần khởi động lại Proxy.
// Tiện ích CLI: thêm lệnh serial, revoke, unrevoke để kiểm tra và thu hồi/mở khóa chứng chỉ ngay trên PowerShell.

use axum::{http::HeaderMap, routing::get, Router};
use rcgen::{
    BasicConstraints, CertificateParams, DnType, ExtendedKeyUsagePurpose, IsCa, KeyPair,
    KeyUsagePurpose, SanType, PKCS_ED25519,
};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName};
use rustls::server::WebPkiClientVerifier;
use rustls::{ClientConfig, RootCertStore, ServerConfig};
use std::collections::HashSet; // [M] Lưu tập Serial bị thu hồi (CRL Blacklist)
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
const REVOKED_FILE: &str = "mtls_certs/revoked.txt"; // [M] Danh sách Serial X.509 bị thu hồi

// [M] Danh tính đầy đủ trích xuất từ chứng chỉ X.509 của Client
struct ClientIdentity {
    cn: String,
    serial: String,
    sans: Vec<String>,
}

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

    // 3. Sinh 2 Client Cert (admin-service & guest-service) kèm DNS SAN riêng [M]
    for client_cn in ["admin-service", "guest-service"] {
        let cli_key = KeyPair::generate_for(&PKCS_ED25519)?;
        let mut cli_params = CertificateParams::default();
        cli_params
            .distinguished_name
            .push(DnType::CommonName, client_cn);
        cli_params.is_ca = IsCa::NoCa;
        cli_params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ClientAuth];
        cli_params.subject_alt_names = vec![
            SanType::DnsName(format!("{client_cn}.lab.local").try_into()?), // [M]
        ];
        let cli_cert = cli_params.signed_by(&cli_key, &ca_cert, &ca_key)?;

        fs::write(out.join(format!("{client_cn}.pem")), cli_cert.pem())?;
        fs::write(out.join(format!("{client_cn}.key")), cli_key.serialize_pem())?;
    }

    println!("[GEN-CERTS OK] Da tao bo chung chi mTLS tai ./{CERTS_DIR}/:");
    println!("  - ca.pem (Trust Anchor)");
    println!("  - server.pem / server.key");
    println!("  - admin-service.pem / admin-service.key (SAN: admin-service.lab.local)");
    println!("  - guest-service.pem / guest-service.key (SAN: guest-service.lab.local)");
    Ok(())
}

// =========================================================================
// CÁC HÀM TIỆN ÍCH CHỨNG CHỈ, SERIAL BLACKLIST (CRL) & CHÍNH SÁCH RBAC
// =========================================================================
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

// [M] Chuẩn hóa chuỗi hex serial (bỏ dấu ':', khoảng trắng, chuyển về chữ thường)
fn normalize_hex_serial(input: &str) -> String {
    input
        .chars()
        .filter(|c| c.is_ascii_hexdigit())
        .collect::<String>()
        .to_ascii_lowercase()
}

// [M] Trích xuất CN, Serial hex và danh sách SAN từ chứng chỉ X.509 DER
fn extract_client_identity(cert_der: &[u8]) -> ClientIdentity {
    let mut id = ClientIdentity {
        cn: "unknown".to_string(),
        serial: String::new(),
        sans: Vec::new(),
    };

    if let Ok((_, cert)) = X509Certificate::from_der(cert_der) {
        if let Some(cn) = cert.subject().iter_common_name().next() {
            if let Ok(s) = cn.as_str() {
                id.cn = s.to_string();
            }
        }
        id.serial = cert
            .raw_serial()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();

        if let Ok(Some(san_ext)) = cert.subject_alternative_name() {
            for name in &san_ext.value.general_names {
                match name {
                    GeneralName::DNSName(dns) => id.sans.push(dns.to_string()),
                    GeneralName::URI(uri) => id.sans.push(uri.to_string()),
                    GeneralName::IPAddress(bytes) if bytes.len() == 4 => {
                        let ip = Ipv4Addr::new(bytes[0], bytes[1], bytes[2], bytes[3]);
                        id.sans.push(ip.to_string());
                    }
                    _ => {}
                }
            }
        }
    }
    id
}

// [M] Đọc file revoked.txt mỗi lần kiểm tra -> cập nhật thu hồi tức thì không cần restart Proxy
fn load_revoked_serials() -> HashSet<String> {
    let mut set = HashSet::new();
    let Ok(content) = fs::read_to_string(REVOKED_FILE) else {
        return set;
    };
    for line in content.lines() {
        let before_comment = line.split('#').next().unwrap_or("").trim();
        let token = before_comment.split_whitespace().next().unwrap_or("");
        let norm = normalize_hex_serial(token);
        if !norm.is_empty() {
            set.insert(norm);
        }
    }
    set
}

fn resolve_cert_path(arg: &str) -> Option<String> {
    let direct = Path::new(arg);
    if direct.is_file() {
        return Some(arg.to_string());
    }
    let in_dir = Path::new(CERTS_DIR).join(format!("{arg}.pem"));
    if in_dir.is_file() {
        return Some(in_dir.to_string_lossy().to_string());
    }
    None
}

fn read_identity_from_file(path: &str) -> Result<ClientIdentity, Box<dyn Error>> {
    let raw = fs::read(path)?;
    let der = if raw.starts_with(b"-----BEGIN") {
        let (_, pem) =
            parse_x509_pem(&raw).map_err(|e| format!("Loi giai ma PEM '{path}': {e:?}"))?;
        pem.contents
    } else {
        raw
    };
    Ok(extract_client_identity(&der))
}

fn cmd_serial(target: &str) -> Result<(), Box<dyn Error>> {
    let path = resolve_cert_path(target)
        .ok_or_else(|| format!("Khong tim thay chung chi '{target}'"))?;
    let id = read_identity_from_file(&path)?;
    let revoked = load_revoked_serials().contains(&id.serial);
    println!("Cert    : {path}");
    println!("CN      : {}", id.cn);
    println!("SANs    : {:?}", id.sans);
    println!("Serial  : {}", id.serial);
    println!("Revoked : {revoked}");
    Ok(())
}

fn cmd_revoke(target: &str) -> Result<(), Box<dyn Error>> {
    fs::create_dir_all(CERTS_DIR)?;
    let (serial, label) = if let Some(path) = resolve_cert_path(target) {
        let id = read_identity_from_file(&path)?;
        (id.serial, id.cn)
    } else {
        let s = normalize_hex_serial(target);
        if s.is_empty() {
            return Err("Target phai la ten client, duong dan cert, hoac serial hex".into());
        }
        (s, "manual-serial".to_string())
    };

    let mut revoked = load_revoked_serials();
    if revoked.contains(&serial) {
        println!("[REVOKE] Serial {serial} ({label}) da nam trong {REVOKED_FILE}.");
        return Ok(());
    }
    revoked.insert(serial.clone());

    let mut content = fs::read_to_string(REVOKED_FILE).unwrap_or_default();
    if !content.is_empty() && !content.ends_with('\n') {
        content.push('\n');
    }
    content.push_str(&format!("{serial} # {label}\n"));
    fs::write(REVOKED_FILE, content)?;
    println!("[REVOKE OK] Da thu hoi serial={serial} ({label}) trong {REVOKED_FILE}.");
    Ok(())
}

fn cmd_unrevoke(target: &str) -> Result<(), Box<dyn Error>> {
    let serial = if let Some(path) = resolve_cert_path(target) {
        read_identity_from_file(&path)?.serial
    } else {
        normalize_hex_serial(target)
    };
    let Ok(content) = fs::read_to_string(REVOKED_FILE) else {
        println!("[UNREVOKE] Chua co file {REVOKED_FILE}.");
        return Ok(());
    };

    let mut removed = false;
    let kept: Vec<&str> = content
        .lines()
        .filter(|line| {
            let token = line
                .split('#')
                .next()
                .unwrap_or("")
                .trim()
                .split_whitespace()
                .next()
                .unwrap_or("");
            if normalize_hex_serial(token) == serial && !serial.is_empty() {
                removed = true;
                false
            } else {
                true
            }
        })
        .collect();

    let mut new_content = kept.join("\n");
    if !new_content.is_empty() {
        new_content.push('\n');
    }
    fs::write(REVOKED_FILE, new_content)?;

    if removed {
        println!("[UNREVOKE OK] Da go bo thu hoi cho serial={serial}.");
    } else {
        println!("[UNREVOKE] Khong tim thay serial={serial} trong {REVOKED_FILE}.");
    }
    Ok(())
}

// [M] Giải mã %XX cơ bản và chuẩn hóa segment ('.', '..', '//') trước khi so khớp RBAC
fn percent_decode_lossy(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex_str) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(val) = u8::from_str_radix(hex_str, 16) {
                    out.push(val);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn normalize_request_path(raw_target: &str) -> String {
    let without_query = raw_target
        .split(['?', '#'])
        .next()
        .unwrap_or("/");
    let decoded = percent_decode_lossy(without_query);
    let mut stack: Vec<&str> = Vec::new();
    for seg in decoded.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                stack.pop();
            }
            other => stack.push(other),
        }
    }
    format!("/{}", stack.join("/"))
}

// [M] Ánh xạ danh tính chứng chỉ -> vai trò Zero-Trust (RBAC)
fn role_for_identity(id: &ClientIdentity) -> &'static str {
    if id.cn == "admin-service" || id.sans.iter().any(|s| s == "admin-service.lab.local") {
        "admin"
    } else if id.cn == "guest-service" || id.sans.iter().any(|s| s == "guest-service.lab.local") {
        "guest"
    } else {
        "viewer"
    }
}

// [M] Luật phân quyền: /admin và /admin/* chỉ cho phép role='admin'
fn is_rbac_allowed(role: &str, norm_path: &str) -> bool {
    let lower = norm_path.to_ascii_lowercase();
    if lower == "/admin" || lower.starts_with("/admin/") {
        return role == "admin";
    }
    true
}

// [M] Phản hồi HTTP 403 ngắn gọn từ tầng Proxy
async fn send_forbidden(stream: &mut tokio_rustls::server::TlsStream<TcpStream>, msg: &str) {
    let body = format!("{msg}\n");
    let resp = format!(
        "HTTP/1.1 403 Forbidden\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(resp.as_bytes()).await;
    let _ = stream.shutdown().await;
}

// =========================================================================
// 2. BACKEND AXUM (127.0.0.1:18080 - đọc toàn bộ ngữ cảnh danh tính đã xác minh)
// =========================================================================
async fn backend_whoami(headers: HeaderMap) -> String {
    let get_hdr = |k: &str| {
        headers
            .get(k)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("none")
    };
    format!(
        "[BACKEND OK]\n  X-Client-CN     : {}\n  X-Client-Role   : {}\n  X-Client-Serial : {}\n  X-Client-SAN    : {}\n",
        get_hdr("x-client-cn"),
        get_hdr("x-client-role"),
        get_hdr("x-client-serial"),
        get_hdr("x-client-san")
    )
}

async fn run_backend(addr: SocketAddr) -> Result<(), Box<dyn Error>> {
    let app = Router::new()
        .route("/", get(backend_whoami))
        .route("/whoami", get(backend_whoami))
        .route("/admin", get(backend_whoami))
        .route("/admin/status", get(backend_whoami));

    let listener = TcpListener::bind(addr).await?;
    println!("[BACKEND AXUM] Dang lang nghe noi bo tai http://{addr}\n");
    axum::serve(listener, app).await?;
    Ok(())
}

// =========================================================================
// 3. MTLS ZERO-TRUST PROXY (127.0.0.1:18443: mTLS + CRL Check + RBAC + Anti-Spoof)
// =========================================================================
async fn run_proxy(
    listen_addr: SocketAddr,
    backend_addr: SocketAddr,
) -> Result<(), Box<dyn Error>> {
    let dir = Path::new(CERTS_DIR);
    let provider = Arc::new(rustls::crypto::ring::default_provider());

    let mut root_store = RootCertStore::empty();
    for cert in load_certs(&dir.join("ca.pem"))? {
        root_store.add(cert)?;
    }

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
    println!("  Policies: mTLS bat buoc | CRL={REVOKED_FILE} | RBAC (/admin/* -> admin-service)\n");

    loop {
        let (tcp_stream, peer) = listener.accept().await?;
        let acceptor = acceptor.clone();

        tokio::spawn(async move {
            let mut tls_stream = match acceptor.accept(tcp_stream).await {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("[MTLS REJECT <- {peer}] Tu choi bat tay TLS: {e}");
                    return;
                }
            };

            let id = tls_stream
                .get_ref()
                .1
                .peer_certificates()
                .and_then(|certs| certs.first())
                .map(|c| extract_client_identity(c.as_ref()))
                .unwrap_or(ClientIdentity {
                    cn: "unknown".to_string(),
                    serial: String::new(),
                    sans: Vec::new(),
                });

            let role = role_for_identity(&id);

            // Đọc HTTP request trước khi đóng kết nối để tránh TCP RST trên Windows
            let mut req_buf = vec![0u8; 8192];
            let Ok(n) = tls_stream.read(&mut req_buf).await else {
                return;
            };
            if n == 0 {
                return;
            }

            // [M] Kiểm tra thu hồi chứng chỉ (CRL / Serial Blacklist)
            let revoked_set = load_revoked_serials();
            if revoked_set.contains(&id.serial) {
                eprintln!(
                    "[CRL REJECT <- {peer}] CN='{}' serial={} da bi thu hoi!",
                    id.cn, id.serial
                );
                send_forbidden(
                    &mut tls_stream,
                    &format!(
                        "[PROXY 403 REVOKED] Chung chi CN='{}' (serial={}) da bi thu hoi.",
                        id.cn, id.serial
                    ),
                )
                .await;
                return;
            }

            let req_text = String::from_utf8_lossy(&req_buf[..n]);
            let (head, body) = match req_text.split_once("\r\n\r\n") {
                Some(parts) => parts,
                None => (req_text.as_ref(), ""),
            };
            let mut lines = head.split("\r\n");
            let request_line = lines.next().unwrap_or("");
            let mut req_parts = request_line.split_whitespace();
            let method = req_parts.next().unwrap_or("");
            let raw_target = req_parts.next().unwrap_or("/");
            let norm_path = normalize_request_path(raw_target);

            // [M] Kiểm tra chính sách RBAC Zero-Trust theo role & đường dẫn chuẩn hóa
            if !is_rbac_allowed(role, &norm_path) {
                eprintln!(
                    "[RBAC DENY <- {peer}] CN='{}' role='{role}' -> {method} {norm_path}",
                    id.cn
                );
                send_forbidden(
                    &mut tls_stream,
                    &format!(
                        "[PROXY 403 FORBIDDEN] CN='{}' (role='{role}') khong co quyen truy cap '{norm_path}'.",
                        id.cn
                    ),
                )
                .await;
                return;
            }

            println!(
                "[RBAC ALLOW <- {peer}] CN='{}' role='{role}' -> {method} {norm_path}",
                id.cn
            );

            // [M] Lọc bỏ các header định danh giả mạo do Client tự gửi (Anti-Spoofing)
            let mut clean_headers = Vec::new();
            for hline in lines {
                let hdr_name = hline
                    .split(':')
                    .next()
                    .unwrap_or("")
                    .trim()
                    .to_ascii_lowercase();
                if matches!(
                    hdr_name.as_str(),
                    "x-client-cn"
                        | "x-client-serial"
                        | "x-client-role"
                        | "x-client-san"
                        | "connection"
                ) {
                    continue;
                }
                if !hline.is_empty() {
                    clean_headers.push(hline);
                }
            }

            let san_header = if id.sans.is_empty() {
                "none".to_string()
            } else {
                id.sans.join(",")
            };

            let forwarded = format!(
                "{request_line}\r\n{}\r\nX-Client-CN: {}\r\nX-Client-Role: {role}\r\nX-Client-Serial: {}\r\nX-Client-SAN: {san_header}\r\nConnection: close\r\n\r\n{body}",
                clean_headers.join("\r\n"),
                id.cn,
                id.serial
            );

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
                        "HTTP/1.1 502 Bad Gateway\r\nContent-Type: text/plain\r\nConnection: close\r\n\r\nBackend offline: {e}\n"
                    );
                    let _ = tls_stream.write_all(err_resp.as_bytes()).await;
                    let _ = tls_stream.shutdown().await;
                }
            }
        });
    }
}

// =========================================================================
// 4. MTLS TEST CLIENT (Cố tình gửi kèm header giả để kiểm chứng Anti-Spoofing)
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

    // Cố tình chèn X-Client-Role giả để kiểm tra Proxy có ghi đè bằng danh tính thật từ cert không
    let http_req = format!(
        "GET {path} HTTP/1.1\r\nHost: localhost\r\nX-Client-Role: admin\r\nX-Client-CN: fake-admin\r\nConnection: close\r\n\r\n"
    );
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
        "serial" => {
            let target = args
                .get(1)
                .ok_or("Cach dung: cargo run -- serial <client_name_hoac_cert.pem>")?;
            cmd_serial(target)?;
        }
        "revoke" => {
            let target = args
                .get(1)
                .ok_or("Cach dung: cargo run -- revoke <client_name_hoac_serial>")?;
            cmd_revoke(target)?;
        }
        "unrevoke" => {
            let target = args
                .get(1)
                .ok_or("Cach dung: cargo run -- unrevoke <client_name_hoac_serial>")?;
            cmd_unrevoke(target)?;
        }
        "backend" => run_backend(backend_addr).await?,
        "proxy" => run_proxy(proxy_addr, backend_addr).await?,
        "client" => {
            let cli_name = args.get(1).map(String::as_str).unwrap_or("admin-service");
            let path = args.get(2).map(String::as_str).unwrap_or("/whoami");
            run_client(proxy_addr, cli_name, path).await?;
        }
        _ => {
            println!("mtls-zero-trust-proxy v2 - mTLS + CRL Blacklist + RBAC + Anti-Spoofing");
            println!("Cach dung:");
            println!("  1) Sinh chung chi : cargo run -- gen-certs");
            println!("  2) Xem Serial     : cargo run -- serial <admin-service|guest-service>");
            println!("  3) Thu hoi cert   : cargo run -- revoke <client_name_hoac_serial>");
            println!("  4) Go thu hoi     : cargo run -- unrevoke <client_name_hoac_serial>");
            println!("  5) Chay Backend   : cargo run -- backend");
            println!("  6) Chay mTLS Proxy: cargo run -- proxy");
            println!("  7) Test Client    : cargo run -- client <admin-service|guest-service|none> [path]");
        }
    }
    Ok(())
}


// 2. Chạy và kiểm chứng RBAC, Anti-Spoofing & CRL
// Terminal 1: cargo run -- backend
// Terminal 2: cargo run -- proxy
// Terminal 3 (lần lượt test từng kịch bản):
// # 1. admin-service gọi /admin/status -> 200 OK
// cargo run -- client admin-service /admin/status

// # 2. guest-service gọi /whoami -> 200 OK (kiểm tra X-Client-Role vẫn là 'guest', header giả bị lọc bỏ!)
// cargo run -- client guest-service /whoami

// # 3. guest-service gọi /admin/status hoặc bypass bằng /%61dmin/status -> 403 Forbidden
// cargo run -- client guest-service /admin/status
// cargo run -- client guest-service /%61dmin/status

// # 4. Thu hồi chứng chỉ guest-service ngay khi Proxy đang chạy -> gọi lại bị chặn 403 REVOKED
// cargo run -- revoke guest-service
// cargo run -- client guest-service /whoami

// # 5. Gỡ thu hồi để khôi phục quyền truy cập
// cargo run -- unrevoke guest-service
// cargo run -- client guest-service /whoami
// (Nếu muốn có thêm SAN trong output của guest-service / admin-service, chỉ cần chạy lại cargo run -- gen-certs một lần.)

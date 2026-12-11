// Bước 1: Kết nối QUIC/UDP + Tự ký TLS 1.3 (src/main.rs)
// Khác với TCP thuần, QUIC bắt buộc mã hóa TLS 1.3 ngay từ tầng Transport. Ở bước này ta tự sinh chứng chỉ TLS bằng rcgen (không cần OpenSSL) và mở 1 Bi-directional Stream để kiểm tra thông tuyến.

#![allow(deprecated)] // [SỬA] Tắt cảnh báo deprecated của `ring` để không phải cài CMake/NASM trên Windows

use quinn::{ClientConfig, Endpoint, ServerConfig};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, SignatureScheme};
use std::env;
use std::net::SocketAddr;
use std::sync::Arc;

const DEFAULT_ADDR: &str = "127.0.0.1:15000";

// =========================================================================
// KHỐI 1: TỰ SINH CHỨNG CHỈ TLS 1.3 CHO SERVER (DÙNG `rcgen`)
// =========================================================================
fn build_server_config() -> Result<ServerConfig, Box<dyn std::error::Error>> {
    let certified = rcgen::generate_simple_self_signed(vec!["localhost".into()])?;
    let cert_der: CertificateDer<'static> = certified.cert.der().clone();
    let key_der = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(
        certified.key_pair.serialize_der(),
    ));

    let server_config = ServerConfig::with_single_cert(vec![cert_der], key_der)?;
    Ok(server_config)
}

// =========================================================================
// KHỐI 2: CẤU HÌNH TLS CHO CLIENT (CHẤP NHẬN CHỨNG CHỈ TỰ KÝ P2P)
// =========================================================================
#[derive(Debug)]
struct SkipServerVerification;

impl ServerCertVerifier for SkipServerVerification {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn verify_tls13_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        rustls::crypto::ring::default_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}

fn build_client_config() -> Result<ClientConfig, Box<dyn std::error::Error>> {
    let crypto = rustls::ClientConfig::builder()
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(SkipServerVerification))
        .with_no_client_auth();

    let quic_crypto = quinn::crypto::rustls::QuicClientConfig::try_from(crypto)?;
    Ok(ClientConfig::new(Arc::new(quic_crypto)))
}

// =========================================================================
// KHỐI 3 [SỬA]: CHẾ ĐỘ RECEIVER — GIỮ CONNECTION SỐNG TỚI KHI CLIENT ĐỌC XONG
// =========================================================================
async fn run_receiver(bind_addr: SocketAddr) -> Result<(), Box<dyn std::error::Error>> {
    let server_config = build_server_config()?;
    let endpoint = Endpoint::server(server_config, bind_addr)?;
    println!("[quic-beam RECV] Dang lang nghe QUIC/UDP tai {}...", bind_addr);

    while let Some(incoming) = endpoint.accept().await {
        tokio::spawn(async move {
            let conn = match incoming.await {
                Ok(c) => c,
                Err(e) => {
                    eprintln!("[RECV] Bat tay QUIC loi: {}", e);
                    return;
                }
            };
            println!("[RECV] (+) Da ket noi P2P voi {}", conn.remote_address());

            // [SỬA] Dùng vòng lặp `while let Ok(...)` để giữ `conn` sống cho tới khi Sender tự đóng kết nối
            while let Ok((mut send, mut recv)) = conn.accept_bi().await {
                if let Ok(data) = recv.read_to_end(64 * 1024).await {
                    let msg = String::from_utf8_lossy(&data);
                    println!("[RECV] Nhan duoc: {}", msg);

                    let reply = format!("QUIC_ACK: Da nhan {} bytes!", data.len());
                    let _ = send.write_all(reply.as_bytes()).await;
                    let _ = send.finish();
                    let _ = send.stopped().await; // [SỬA] Chờ Sender nhận đủ dữ liệu + FIN trước khi thả stream
                }
            }
        });
    }
    Ok(())
}

// =========================================================================
// KHỐI 4: CHẾ ĐỘ SENDER (QUIC CLIENT KẾT NỐI TỚI RECEIVER)
// =========================================================================
async fn run_sender(target_addr: SocketAddr, message: &str) -> Result<(), Box<dyn std::error::Error>> {
    let mut endpoint = Endpoint::client("0.0.0.0:0".parse()?)?;
    endpoint.set_default_client_config(build_client_config()?);

    println!("[quic-beam SEND] Dang ket noi QUIC toi {}...", target_addr);
    let conn = endpoint.connect(target_addr, "localhost")?.await?;
    println!("[SEND] Da thong tuyen TLS 1.3 voi {}", conn.remote_address());

    let (mut send, mut recv) = conn.open_bi().await?;
    send.write_all(message.as_bytes()).await?;
    send.finish()?;

    let resp = recv.read_to_end(64 * 1024).await?;
    println!("[SEND] Phan hoi tu Receiver: {}", String::from_utf8_lossy(&resp));

    conn.close(0u32.into(), b"done");
    endpoint.wait_idle().await;
    Ok(())
}

// =========================================================================
// KHỐI 5: MAIN — CÀI CRYPTO PROVIDER & ĐIỀU PHỐI CLI
// =========================================================================
#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let _ = rustls::crypto::ring::default_provider().install_default();

    let args: Vec<String> = env::args().collect();
    match args.get(1).map(|s| s.as_str()) {
        Some("recv") => {
            let addr: SocketAddr = args.get(2).map(|s| s.as_str()).unwrap_or(DEFAULT_ADDR).parse()?;
            run_receiver(addr).await?;
        }
        Some("send") => {
            let addr: SocketAddr = args.get(2).map(|s| s.as_str()).unwrap_or(DEFAULT_ADDR).parse()?;
            let msg = args.get(3).map(|s| s.as_str()).unwrap_or("Hello qua QUIC/UDP!");
            run_sender(addr, msg).await?;
        }
        _ => {
            println!("Cach dung quic-beam (Buoc 1):");
            println!("  Receiver : cargo run -- recv [ip:port]");
            println!("  Sender   : cargo run -- send [ip:port] [message]");
        }
    }
    Ok(())
}

// Chạy thử Bước 1 trên 2 cửa sổ PowerShell:
// Cửa sổ 1 (Receiver):

// PowerShell


// cargo run -- recv
// Cửa sổ 2 (Sender):

// PowerShell


// cargo run -- send 127.0.0.1:15000 "Test QUIC TLS 1.3 thanh cong!"
// Nếu Cửa sổ 2 in ra Phan hoi tu Receiver: QUIC_ACK: Da nhan 30 bytes! là đường ống QUIC/UDP + TLS 1.3 đã thông. Chạy xong báo mình để sang Bước 2: Truyền file thực tế + tín
// Kết quả benchmark này rất thực tế — trên 127.0.0.1 (loopback), HTTP/1.1 nhanh hơn HTTP/3 vì 3 lý do kỹ thuật:
// Plaintext vs TLS 1.3: HTTP/1.1 trong bài lab đang chạy TCP trần (không mã hóa), còn HTTP/3 bắt buộc bắt tay TLS 1.3 và mã hóa AEAD trên từng gói tin.
// Mạng 0 ms RTT, 0% mất gói: Lợi thế lớn nhất của QUIC (1-RTT/0-RTT và tránh Head-of-Line Blocking khi rớt gói) chỉ bộc lộ rõ trên mạng thật có độ trễ (30–100 ms) hoặc mất gói (1–3%).
// Kernel TCP vs User-space QUIC: TCP được tối ưu sâu trong nhân hệ điều hành, còn quinn xử lý toàn bộ framing/congestion control ở user-space (chưa kể nếu Terminal 1 đang chạy cargo run bản debug thì phía Server chưa được tối ưu hóa).

// WebTransport (Bi-Stream, Uni-Stream & Datagram) qua ALPN
// Trên cùng 1 cổng UDP 127.0.0.1:18443, ta sẽ dùng ALPN routing để phân luồng ngay sau khi bắt tay TLS 1.3:
// Nếu Client đàm phán ALPN h3 → chuyển vào bộ xử lý HTTP/3.
// Nếu Client đàm phán ALPN wt-lab → chuyển vào phiên WebTransport-style với đủ 3 kênh đặc trưng: Bidirectional Stream (RPC 2 chiều), Unidirectional Stream (Server Push 1 chiều), và Unreliable Datagram (telemetry độ trễ thấp).

use bytes::{Buf, Bytes};
use futures_util::future::poll_fn;
use http::{Request, Response, StatusCode};
use quinn::crypto::rustls::{HandshakeData, QuicClientConfig, QuicServerConfig}; // [M] Thêm HandshakeData để đọc giao thức ALPN đã đàm phán
use quinn::{ClientConfig, Connection, Endpoint, ServerConfig}; // [M] Thêm Connection để truyền vào hàm xử lý riêng cho WebTransport
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::RootCertStore;
use std::env;
use std::error::Error;
use std::fs;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

const CERT_PATH: &str = "h3_cert.der";
const KEY_PATH: &str = "h3_key.der";
const ALPN_H3: &[u8] = b"h3";
const ALPN_WT: &[u8] = b"wt-lab"; // [M] Mã ALPN riêng cho phiên WebTransport-style chạy chung cổng UDP với HTTP/3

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
    println!("[CERT] Da sinh chung chi HTTP/3 self-signed: {CERT_PATH}, {KEY_PATH}");

    Ok((
        cert_der,
        PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key_der)),
    ))
}

async fn run_http1_server(addr: SocketAddr) -> Result<(), Box<dyn Error + Send + Sync>> {
    let listener = TcpListener::bind(addr).await?;
    println!("[HTTP/1.1 SERVER] Dang lang nghe TCP tai http://{addr}");

    loop {
        let (mut stream, _) = listener.accept().await?;
        tokio::spawn(async move {
            let mut reader = BufReader::new(&mut stream);
            let mut line = String::new();
            loop {
                line.clear();
                match reader.read_line(&mut line).await {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {}
                }
                loop {
                    line.clear();
                    match reader.read_line(&mut line).await {
                        Ok(0) | Err(_) => return,
                        Ok(_) if line == "\r\n" || line == "\n" => break,
                        Ok(_) => {}
                    }
                }
                let resp = b"HTTP/1.1 200 OK\r\nContent-Length: 7\r\nConnection: close\r\n\r\npong-h1";
                if reader.get_mut().write_all(resp).await.is_err() {
                    break;
                }
                break;
            }
        });
    }
}

// [M] Xử lý phiên WebTransport-style trên QUIC: hỗ trợ đồng thời Uni-Stream (Push), Bi-Stream (RPC) và Datagram
async fn handle_wt_session(conn: Connection) { // [M]
    let remote = conn.remote_address(); // [M]
    println!("[WT SERVER] Bat dau phien WebTransport-style voi {remote}"); // [M]

    // [M] 1. Server chủ động mở 1 Unidirectional Stream đẩy thông báo chào mừng xuống Client (giống Server Push / SSE)
    if let Ok(mut uni_send) = conn.open_uni().await { // [M]
        let _ = uni_send.write_all(b"[WT SERVER PUSH] Chao mung vao phien WebTransport!").await; // [M]
        let _ = uni_send.finish(); // [M]
    } // [M]

    // [M] 2. Task nền nhận và phản hồi các gói Unreliable Datagram (telemetry độ trễ thấp)
    let dgram_conn = conn.clone(); // [M]
    tokio::spawn(async move { // [M]
        while let Ok(dgram) = dgram_conn.read_datagram().await { // [M]
            let msg = String::from_utf8_lossy(&dgram); // [M]
            println!("[WT SERVER <- {remote} | DATAGRAM] {msg}"); // [M]
            let reply = format!("[WT DGRAM ACK] {msg}"); // [M]
            if dgram_conn.send_datagram(Bytes::from(reply)).is_err() { // [M]
                break; // [M]
            } // [M]
        } // [M]
    }); // [M]

    // [M] 3. Vòng lặp nhận các Bidirectional Stream (RPC / lệnh điều khiển tin cậy 2 chiều)
    while let Ok((mut send, mut recv)) = conn.accept_bi().await { // [M]
        tokio::spawn(async move { // [M]
            if let Ok(data) = recv.read_to_end(64 * 1024).await { // [M]
                let msg = String::from_utf8_lossy(&data); // [M]
                println!("[WT SERVER <- {remote} | BI-STREAM] {msg}"); // [M]
                let reply = format!("[WT BI-ECHO] {msg}"); // [M]
                let _ = send.write_all(reply.as_bytes()).await; // [M]
                let _ = send.finish(); // [M]
            } // [M]
        }); // [M]
    } // [M]

    println!("[WT SERVER] Ket thuc phien voi {remote}"); // [M]
} // [M]

async fn run_server(h3_addr: SocketAddr, h1_addr: SocketAddr) -> Result<(), Box<dyn Error>> {
    let (cert_der, key_der) = load_or_generate_cert()?;

    tokio::spawn(async move {
        if let Err(e) = run_http1_server(h1_addr).await {
            eprintln!("[HTTP/1.1 ERR] {e}");
        }
    });

    let mut tls_config = rustls::ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(vec![cert_der], key_der)?;
    // [M] Khai báo hỗ trợ cả 2 giao thức ALPN ("h3" và "wt-lab") trên cùng 1 cổng UDP
    tls_config.alpn_protocols = vec![ALPN_H3.to_vec(), ALPN_WT.to_vec()]; // [M]

    let quic_crypto = QuicServerConfig::try_from(tls_config)?;
    let server_config = ServerConfig::with_crypto(Arc::new(quic_crypto));

    let endpoint = Endpoint::server(server_config, h3_addr)?;
    println!("[QUIC SERVER] Dang lang nghe UDP tai https://{h3_addr} (ALPN: h3, wt-lab)"); // [M]

    while let Some(incoming) = endpoint.accept().await {
        tokio::spawn(async move {
            match incoming.await {
                Ok(conn) => {
                    let remote = conn.remote_address();

                    // [M] Kiểm tra mã ALPN mà Client đã đàm phán trong quá trình bắt tay TLS 1.3
                    let alpn = conn // [M]
                        .handshake_data() // [M]
                        .and_then(|d| d.downcast::<HandshakeData>().ok()) // [M]
                        .and_then(|d| d.protocol); // [M]

                    if alpn.as_deref() == Some(ALPN_WT) { // [M] Nếu là "wt-lab" -> chuyển sang bộ xử lý WebTransport-style
                        handle_wt_session(conn).await; // [M]
                        return; // [M]
                    } // [M]

                    println!("[HTTP/3 SERVER] Client ket noi: {remote}");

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

                    loop {
                        match h3_conn.accept().await {
                            Ok(Some(resolver)) => {
                                tokio::spawn(async move {
                                    let (req, mut stream) = match resolver.resolve_request().await {
                                        Ok(pair) => pair,
                                        Err(e) => {
                                            eprintln!("[HTTP/3 ERR] Loi resolve request: {e}");
                                            return;
                                        }
                                    };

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

                                    let resp = Response::builder()
                                        .status(status)
                                        .header("content-type", "text/plain; charset=utf-8")
                                        .header("server", "rust-h3-quinn")
                                        .body(())
                                        .unwrap();

                                    if let Err(e) = stream.send_response(resp).await {
                                        eprintln!("[HTTP/3 ERR] Loi gui header: {e}");
                                        return;
                                    }
                                    if let Err(e) = stream.send_data(Bytes::from(body)).await {
                                        eprintln!("[HTTP/3 ERR] Loi gui body: {e}");
                                        return;
                                    }
                                    let _ = stream.finish().await;
                                });
                            }
                            Ok(None) => break,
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

async fn run_client(server_addr: SocketAddr) -> Result<(), Box<dyn Error>> {
    if !Path::new(CERT_PATH).exists() {
        return Err(format!("Chua tim thay {CERT_PATH}. Hay chay 'server' truoc!").into());
    }

    let cert_bytes = fs::read(CERT_PATH)?;
    let mut roots = RootCertStore::empty();
    roots.add(CertificateDer::from(cert_bytes))?;

    let mut tls_config = rustls::ClientConfig::builder()
        .with_root_certificates(roots)
        .with_no_client_auth();
    tls_config.alpn_protocols = vec![ALPN_H3.to_vec()];

    let quic_crypto = QuicClientConfig::try_from(tls_config)?;
    let mut endpoint = Endpoint::client("0.0.0.0:0".parse()?)?;
    endpoint.set_default_client_config(ClientConfig::new(Arc::new(quic_crypto)));

    println!("[HTTP/3 CLIENT] Dang ket noi QUIC toi {server_addr}...");
    let conn = endpoint.connect(server_addr, "localhost")?.await?;
    println!("[HTTP/3 CLIENT] Ket noi thanh cong! (RTT: {:?})\n", conn.rtt());

    let (mut driver, mut send_request) = h3::client::new(h3_quinn::Connection::new(conn)).await?;
    let driver_task = tokio::spawn(async move {
        let _ = poll_fn(|cx| driver.poll_close(cx)).await;
    });

    for path in ["/", "/ping"] {
        let uri = format!("https://localhost{path}");
        let req = Request::builder().uri(&uri).body(())?;

        let mut stream = send_request.send_request(req).await?;
        stream.finish().await?;

        let resp = stream.recv_response().await?;
        let mut body_bytes = Vec::new();
        while let Some(mut chunk) = stream.recv_data().await? {
            let bytes = chunk.copy_to_bytes(chunk.remaining());
            body_bytes.extend_from_slice(&bytes);
        }

        println!(
            "[HTTP/3 CLIENT <- {path}] {:?} {} | Body: {}",
            resp.version(),
            resp.status(),
            String::from_utf8_lossy(&body_bytes)
        );
    }

    drop(send_request);
    let _ = driver_task.await;
    endpoint.wait_idle().await;

    Ok(())
}

// [M] Chạy Client WebTransport-style: test đồng thời Uni-Stream (nhận Push), Bi-Stream (RPC) và Datagram
async fn run_wt_client(server_addr: SocketAddr) -> Result<(), Box<dyn Error>> { // [M]
    if !Path::new(CERT_PATH).exists() { // [M]
        return Err(format!("Chua tim thay {CERT_PATH}. Hay chay 'server' truoc!").into()); // [M]
    } // [M]

    let cert_bytes = fs::read(CERT_PATH)?; // [M]
    let mut roots = RootCertStore::empty(); // [M]
    roots.add(CertificateDer::from(cert_bytes))?; // [M]

    let mut tls_config = rustls::ClientConfig::builder() // [M]
        .with_root_certificates(roots) // [M]
        .with_no_client_auth(); // [M]
    tls_config.alpn_protocols = vec![ALPN_WT.to_vec()]; // [M] Yêu cầu đàm phán ALPN "wt-lab" để vào phiên WebTransport

    let quic_crypto = QuicClientConfig::try_from(tls_config)?; // [M]
    let mut endpoint = Endpoint::client("0.0.0.0:0".parse()?)?; // [M]
    endpoint.set_default_client_config(ClientConfig::new(Arc::new(quic_crypto))); // [M]

    println!("[WT CLIENT] Dang ket noi WebTransport-style toi {server_addr}..."); // [M]
    let conn = endpoint.connect(server_addr, "localhost")?.await?; // [M]
    println!("[WT CLIENT] Ket noi thanh cong! (RTT: {:?})\n", conn.rtt()); // [M]

    // [M] 1. Nhận gói Server Push qua Unidirectional Stream
    let mut uni_recv = conn.accept_uni().await?; // [M]
    let push_data = uni_recv.read_to_end(64 * 1024).await?; // [M]
    println!("[WT CLIENT <- UNI-STREAM] {}", String::from_utf8_lossy(&push_data)); // [M]

    // [M] 2. Gửi lệnh tin cậy 2 chiều qua Bidirectional Stream
    let (mut bi_send, mut bi_recv) = conn.open_bi().await?; // [M]
    bi_send.write_all(b"CMD: get_robot_status").await?; // [M]
    bi_send.finish()?; // [M]
    let bi_resp = bi_recv.read_to_end(64 * 1024).await?; // [M]
    println!("[WT CLIENT <- BI-STREAM]  {}", String::from_utf8_lossy(&bi_resp)); // [M]

    // [M] 3. Gửi 3 gói Unreliable Datagram (giả lập tọa độ thời gian thực)
    for seq in 1..=3 { // [M]
        let payload = format!("POSE seq={seq} x=1.{seq} y=2.{seq}"); // [M]
        conn.send_datagram(Bytes::from(payload))?; // [M]
        let dgram_resp = conn.read_datagram().await?; // [M]
        println!("[WT CLIENT <- DATAGRAM]   {}", String::from_utf8_lossy(&dgram_resp)); // [M]
    } // [M]

    conn.close(0u32.into(), b"wt done"); // [M]
    endpoint.wait_idle().await; // [M]
    Ok(()) // [M]
} // [M]

fn print_bench_stats(label: &str, mut latencies_ms: Vec<f64>, total_ms: f64) {
    latencies_ms.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let n = latencies_ms.len();
    let p50 = latencies_ms[n / 2];
    let p95 = latencies_ms[((n as f64) * 0.95) as usize % n];
    let rps = (n as f64) / (total_ms / 1000.0);
    println!(
        "| {:<18} | {:>6} req | {:>8.2} ms | {:>7.2} ms | {:>7.2} ms | {:>9.1} req/s |",
        label, n, total_ms, p50, p95, rps
    );
}

async fn bench_http1(addr: SocketAddr, count: usize) -> Result<(), Box<dyn Error>> {
    let started = Instant::now();
    let mut handles = Vec::with_capacity(count);

    for _ in 0..count {
        handles.push(tokio::spawn(async move {
            let t0 = Instant::now();
            let mut stream = TcpStream::connect(addr).await?;
            stream
                .write_all(b"GET /ping HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
                .await?;
            let mut buf = Vec::new();
            stream.read_to_end(&mut buf).await?;
            Ok::<f64, Box<dyn Error + Send + Sync>>(t0.elapsed().as_secs_f64() * 1000.0)
        }));
    }

    let mut latencies = Vec::with_capacity(count);
    for h in handles {
        latencies.push(h.await?.map_err(|e| e as Box<dyn Error>)?);
    }
    print_bench_stats("HTTP/1.1 (TCP)", latencies, started.elapsed().as_secs_f64() * 1000.0);
    Ok(())
}

async fn bench_http3(addr: SocketAddr, count: usize) -> Result<(), Box<dyn Error>> {
    if !Path::new(CERT_PATH).exists() {
        return Err(format!("Chua tim thay {CERT_PATH}. Hay chay 'server' truoc!").into());
    }

    let cert_bytes = fs::read(CERT_PATH)?;
    let mut roots = RootCertStore::empty();
    roots.add(CertificateDer::from(cert_bytes))?;
    let mut tls_config = rustls::ClientConfig::builder()
        .with_root_certificates(roots)
        .with_no_client_auth();
    tls_config.alpn_protocols = vec![ALPN_H3.to_vec()];

    let quic_crypto = QuicClientConfig::try_from(tls_config)?;
    let mut endpoint = Endpoint::client("0.0.0.0:0".parse()?)?;
    endpoint.set_default_client_config(ClientConfig::new(Arc::new(quic_crypto)));

    let started = Instant::now();
    let conn = endpoint.connect(addr, "localhost")?.await?;
    let (mut driver, send_request) = h3::client::new(h3_quinn::Connection::new(conn)).await?;
    let driver_task = tokio::spawn(async move {
        let _ = poll_fn(|cx| driver.poll_close(cx)).await;
    });

    let mut handles = Vec::with_capacity(count);
    for _ in 0..count {
        let mut sr = send_request.clone();
        handles.push(tokio::spawn(async move {
            let t0 = Instant::now();
            let req = Request::builder().uri("https://localhost/ping").body(())?;
            let mut stream = sr.send_request(req).await?;
            stream.finish().await?;
            let _resp = stream.recv_response().await?;
            while let Some(mut chunk) = stream.recv_data().await? {
                let _ = chunk.copy_to_bytes(chunk.remaining());
            }
            Ok::<f64, Box<dyn Error + Send + Sync>>(t0.elapsed().as_secs_f64() * 1000.0)
        }));
    }

    let mut latencies = Vec::with_capacity(count);
    for h in handles {
        latencies.push(h.await?.map_err(|e| e as Box<dyn Error>)?);
    }
    print_bench_stats("HTTP/3 (QUIC)", latencies, started.elapsed().as_secs_f64() * 1000.0);

    drop(send_request);
    let _ = driver_task.await;
    endpoint.wait_idle().await;
    Ok(())
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let _ = rustls::crypto::ring::default_provider().install_default();

    let args: Vec<String> = env::args().skip(1).collect();
    let mode = args.first().map(String::as_str).unwrap_or("server");
    let h1_addr: SocketAddr = "127.0.0.1:18083".parse()?;

    match mode {
        "server" => {
            let h3_addr: SocketAddr = args
                .get(1)
                .map(String::as_str)
                .unwrap_or("127.0.0.1:18443")
                .parse()?;
            run_server(h3_addr, h1_addr).await?;
        }
        "client" => {
            let h3_addr: SocketAddr = args
                .get(1)
                .map(String::as_str)
                .unwrap_or("127.0.0.1:18443")
                .parse()?;
            run_client(h3_addr).await?;
        }
        "wt" => { // [M] Chế độ chạy Client WebTransport-style (ALPN "wt-lab")
            let wt_addr: SocketAddr = args
                .get(1)
                .map(String::as_str)
                .unwrap_or("127.0.0.1:18443")
                .parse()?;
            run_wt_client(wt_addr).await?;
        }
        "bench" => {
            let count: usize = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(100);
            println!("\n=== BENCHMARK: {count} REQUEST SONG SONG (HTTP/1.1 vs HTTP/3) ===");
            println!("| {:<18} | {:>10} | {:>11} | {:>10} | {:>10} | {:>15} |", "Giao thuc", "So luong", "Tong TG", "p50", "p95", "Thong luong");
            println!("|{:-<20}|{:-<12}|{:-<13}|{:-<12}|{:-<12}|{:-<17}|", "", "", "", "", "", "");
            bench_http1(h1_addr, count).await?;
            bench_http3("127.0.0.1:18443".parse()?, count).await?;
        }
        _ => {
            println!("Cach dung:");
            println!("  1) Chay Server (H3 + WT + H1) : cargo run -- server [127.0.0.1:18443]"); // [M]
            println!("  2) Chay Client H3             : cargo run -- client [127.0.0.1:18443]");
            println!("  3) Chay Client WebTransport   : cargo run -- wt [127.0.0.1:18443]"); // [M]
            println!("  4) Chay Benchmark             : cargo run --release -- bench [100]");
        }
    }

    Ok(())
}

// 2. Chạy và kiểm tra
// Terminal 1 (Khởi động Server hỗ trợ cả h3 và wt-lab trên cùng cổng 18443):
// cargo run -- server
// Terminal 2 (Test lần lượt HTTP/3 Client và WebTransport-style Client trên cùng 1 cổng):
// # 1. Kết nối bằng ALPN "h3"
// cargo run -- client

// # 2. Kết nối bằng ALPN "wt-lab" (Uni-Stream Push + Bi-Stream RPC + 3 Datagrams)
// cargo run -- wt

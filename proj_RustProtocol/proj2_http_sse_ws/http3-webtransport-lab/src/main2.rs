// Sang Bước 2 của http3-webtransport-lab: chạy song song HTTP/1.1 Server (TCP) và HTTP/3 Server (UDP/QUIC), đồng thời thêm chế độ bench gửi đồng loạt nhiều request song song để đo và so sánh trực tiếp độ trễ (p50 / p95 / tổng thời gian / req/s) giữa hai giao thức.

use bytes::{Buf, Bytes};
use futures_util::future::poll_fn;
use http::{Request, Response, StatusCode};
use quinn::crypto::rustls::{QuicClientConfig, QuicServerConfig};
use quinn::{ClientConfig, Endpoint, ServerConfig};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::RootCertStore;
use std::env;
use std::error::Error;
use std::fs;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
use std::time::Instant; // [M] Đo thời gian chính xác từng request (micro-giây / mili-giây) cho benchmark
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader}; // [M] Đọc/ghi luồng TCP cho HTTP/1.1 Server & Client benchmark
use tokio::net::{TcpListener, TcpStream}; // [M] Socket TCP để chạy song song HTTP/1.1 đối chứng với HTTP/3

const CERT_PATH: &str = "h3_cert.der";
const KEY_PATH: &str = "h3_key.der";
const ALPN_H3: &[u8] = b"h3";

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

// [M] Chạy HTTP/1.1 Server gọn nhẹ trên TCP (cổng h1_addr) để làm đối chứng benchmark với HTTP/3
async fn run_http1_server(addr: SocketAddr) -> Result<(), Box<dyn Error + Send + Sync>> { // [M]
    let listener = TcpListener::bind(addr).await?; // [M] Mở cổng TCP lắng nghe HTTP/1.1
    println!("[HTTP/1.1 SERVER] Dang lang nghe TCP tai http://{addr}"); // [M]

    loop { // [M] Chấp nhận các kết nối TCP đến
        let (mut stream, _) = listener.accept().await?; // [M]
        tokio::spawn(async move { // [M] Xử lý từng kết nối TCP trên task độc lập
            let mut reader = BufReader::new(&mut stream); // [M] Bọc BufReader để đọc từng dòng header
            let mut line = String::new(); // [M] Bộ đệm tạm cho mỗi dòng header
            loop { // [M] Hỗ trợ Keep-Alive để đọc nhiều request trên 1 kết nối nếu cần
                line.clear(); // [M]
                match reader.read_line(&mut line).await { // [M] Đọc Request Line đầu tiên
                    Ok(0) | Err(_) => break, // [M] Client đóng kết nối hoặc lỗi socket
                    Ok(_) => {} // [M]
                }
                loop { // [M] Đọc bỏ toàn bộ phần Header cho tới dòng trống \r\n
                    line.clear(); // [M]
                    match reader.read_line(&mut line).await { // [M]
                        Ok(0) | Err(_) => return, // [M]
                        Ok(_) if line == "\r\n" || line == "\n" => break, // [M] Gặp dòng trống kết thúc header
                        Ok(_) => {} // [M]
                    }
                }
                // [M] Trả về gói HTTP/1.1 Response cố định cho /ping
                let resp = b"HTTP/1.1 200 OK\r\nContent-Length: 7\r\nConnection: close\r\n\r\npong-h1"; // [M]
                if reader.get_mut().write_all(resp).await.is_err() { // [M] Ghi phản hồi ra socket
                    break; // [M]
                }
                break; // [M] Đóng kết nối sau mỗi request độc lập (mô phỏng kết nối mới trên TCP)
            }
        });
    }
}

async fn run_server(h3_addr: SocketAddr, h1_addr: SocketAddr) -> Result<(), Box<dyn Error>> { // [M] Nhận thêm địa chỉ h1_addr để chạy song song cả 2 server
    let (cert_der, key_der) = load_or_generate_cert()?;

    // [M] Khởi chạy HTTP/1.1 Server (TCP) chạy nền song song với HTTP/3 Server (UDP)
    tokio::spawn(async move { // [M]
        if let Err(e) = run_http1_server(h1_addr).await { // [M]
            eprintln!("[HTTP/1.1 ERR] {e}"); // [M]
        } // [M]
    }); // [M]

    let mut tls_config = rustls::ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(vec![cert_der], key_der)?;
    tls_config.alpn_protocols = vec![ALPN_H3.to_vec()];

    let quic_crypto = QuicServerConfig::try_from(tls_config)?;
    let server_config = ServerConfig::with_crypto(Arc::new(quic_crypto));

    let endpoint = Endpoint::server(server_config, h3_addr)?;
    println!("[HTTP/3 SERVER] Dang lang nghe UDP/QUIC tai https://{h3_addr} (ALPN: h3)");

    while let Some(incoming) = endpoint.accept().await {
        tokio::spawn(async move {
            match incoming.await {
                Ok(conn) => {
                    let remote = conn.remote_address();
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

// [M] Hàm tính toán và in thống kê độ trễ (p50, p95, tổng thời gian, thông lượng req/s)
fn print_bench_stats(label: &str, mut latencies_ms: Vec<f64>, total_ms: f64) { // [M]
    latencies_ms.sort_by(|a, b| a.partial_cmp(b).unwrap()); // [M] Sắp xếp tăng dần để lấy phân vị p50 và p95
    let n = latencies_ms.len(); // [M] Tổng số request đã hoàn thành
    let p50 = latencies_ms[n / 2]; // [M] Trung vị (50% request nhanh hơn mức này)
    let p95 = latencies_ms[((n as f64) * 0.95) as usize % n]; // [M] Phân vị 95% (độ trễ đuôi)
    let rps = (n as f64) / (total_ms / 1000.0); // [M] Thông lượng (Requests per second)
    println!( // [M] In thành hàng bảng gọn gàng
        "| {:<18} | {:>6} req | {:>8.2} ms | {:>7.2} ms | {:>7.2} ms | {:>9.1} req/s |",
        label, n, total_ms, p50, p95, rps
    );
}

// [M] Benchmark HTTP/1.1: gửi N request song song (mỗi request mở 1 kết nối TCP độc lập)
async fn bench_http1(addr: SocketAddr, count: usize) -> Result<(), Box<dyn Error>> { // [M]
    let started = Instant::now(); // [M] Mốc bắt đầu toàn bài test HTTP/1.1
    let mut handles = Vec::with_capacity(count); // [M] Danh sách các task chạy song song

    for _ in 0..count { // [M] Khởi chạy đồng loạt `count` request
        handles.push(tokio::spawn(async move { // [M]
            let t0 = Instant::now(); // [M] Bắt đầu đo độ trễ riêng của request này
            let mut stream = TcpStream::connect(addr).await?; // [M] Bắt tay TCP 3 bước
            stream
                .write_all(b"GET /ping HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
                .await?; // [M] Gửi HTTP/1.1 Request
            let mut buf = Vec::new(); // [M]
            stream.read_to_end(&mut buf).await?; // [M] Đọc trọn vẹn phản hồi
            Ok::<f64, Box<dyn Error + Send + Sync>>(t0.elapsed().as_secs_f64() * 1000.0) // [M] Trả về độ trễ (ms)
        }));
    }

    let mut latencies = Vec::with_capacity(count); // [M] Gom toàn bộ độ trễ đo được
    for h in handles { // [M]
        latencies.push(h.await?.map_err(|e| e as Box<dyn Error>)?); // [M]
    }
    print_bench_stats("HTTP/1.1 (TCP)", latencies, started.elapsed().as_secs_f64() * 1000.0); // [M]
    Ok(()) // [M]
}

// [M] Benchmark HTTP/3: gửi N request song song ghép kênh (multiplex) trên CÙNG 1 kết nối QUIC
async fn bench_http3(addr: SocketAddr, count: usize) -> Result<(), Box<dyn Error>> { // [M]
    if !Path::new(CERT_PATH).exists() { // [M]
        return Err(format!("Chua tim thay {CERT_PATH}. Hay chay 'server' truoc!").into()); // [M]
    }

    let cert_bytes = fs::read(CERT_PATH)?; // [M]
    let mut roots = RootCertStore::empty(); // [M]
    roots.add(CertificateDer::from(cert_bytes))?; // [M]
    let mut tls_config = rustls::ClientConfig::builder() // [M]
        .with_root_certificates(roots)
        .with_no_client_auth();
    tls_config.alpn_protocols = vec![ALPN_H3.to_vec()]; // [M]

    let quic_crypto = QuicClientConfig::try_from(tls_config)?; // [M]
    let mut endpoint = Endpoint::client("0.0.0.0:0".parse()?)?; // [M]
    endpoint.set_default_client_config(ClientConfig::new(Arc::new(quic_crypto))); // [M]

    let started = Instant::now(); // [M] Tính cả thời gian bắt tay QUIC + TLS 1.3 ban đầu
    let conn = endpoint.connect(addr, "localhost")?.await?; // [M] Chỉ cần bắt tay 1 lần duy nhất
    let (mut driver, send_request) = h3::client::new(h3_quinn::Connection::new(conn)).await?; // [M]
    let driver_task = tokio::spawn(async move { // [M]
        let _ = poll_fn(|cx| driver.poll_close(cx)).await; // [M]
    });

    let mut handles = Vec::with_capacity(count); // [M]
    for _ in 0..count { // [M] Bắn đồng loạt `count` request trên các QUIC Stream độc lập
        let mut sr = send_request.clone(); // [M] Clone handle gửi request (dùng chung 1 kết nối QUIC)
        handles.push(tokio::spawn(async move { // [M]
            let t0 = Instant::now(); // [M]
            let req = Request::builder().uri("https://localhost/ping").body(())?; // [M]
            let mut stream = sr.send_request(req).await?; // [M] Mở stream mới không cần bắt tay lại
            stream.finish().await?; // [M]
            let _resp = stream.recv_response().await?; // [M] Nhận Response Header
            while let Some(mut chunk) = stream.recv_data().await? { // [M] Đọc hết Body
                let _ = chunk.copy_to_bytes(chunk.remaining()); // [M]
            }
            Ok::<f64, Box<dyn Error + Send + Sync>>(t0.elapsed().as_secs_f64() * 1000.0) // [M] Trả về độ trễ (ms)
        }));
    }

    let mut latencies = Vec::with_capacity(count); // [M]
    for h in handles { // [M]
        latencies.push(h.await?.map_err(|e| e as Box<dyn Error>)?); // [M]
    }
    print_bench_stats("HTTP/3 (QUIC)", latencies, started.elapsed().as_secs_f64() * 1000.0); // [M]

    drop(send_request); // [M]
    let _ = driver_task.await; // [M]
    endpoint.wait_idle().await; // [M]
    Ok(()) // [M]
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let _ = rustls::crypto::ring::default_provider().install_default();

    let args: Vec<String> = env::args().skip(1).collect();
    let mode = args.first().map(String::as_str).unwrap_or("server");
    let h1_addr: SocketAddr = "127.0.0.1:18083".parse()?;

    match mode {
        "server" => {
            let h3_addr: SocketAddr = args // [M] Chỉ parse địa chỉ UDP khi chạy chế độ server
                .get(1)
                .map(String::as_str)
                .unwrap_or("127.0.0.1:18443")
                .parse()?;
            run_server(h3_addr, h1_addr).await?;
        }
        "client" => {
            let h3_addr: SocketAddr = args // [M] Chỉ parse địa chỉ UDP khi chạy chế độ client
                .get(1)
                .map(String::as_str)
                .unwrap_or("127.0.0.1:18443")
                .parse()?;
            run_client(h3_addr).await?;
        }
        "bench" => {
            let count: usize = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(100); // [M] args[1] giờ chỉ được parse thành số lượng request
            println!("\n=== BENCHMARK: {count} REQUEST SONG SONG (HTTP/1.1 vs HTTP/3) ===");
            println!("| {:<18} | {:>10} | {:>11} | {:>10} | {:>10} | {:>15} |", "Giao thuc", "So luong", "Tong TG", "p50", "p95", "Thong luong");
            println!("|{:-<20}|{:-<12}|{:-<13}|{:-<12}|{:-<12}|{:-<17}|", "", "", "", "", "", "");
            bench_http1(h1_addr, count).await?;
            bench_http3("127.0.0.1:18443".parse()?, count).await?;
        }
        _ => {
            println!("Cach dung:");
            println!("  1) Chay Server (H3 + H1) : cargo run -- server [127.0.0.1:18443]");
            println!("  2) Chay Client H3        : cargo run -- client [127.0.0.1:18443]");
            println!("  3) Chay Benchmark        : cargo run -- bench [100]");
        }
    }

    Ok(())
}


// 2. Chạy và so sánh kết quả Benchmark
// Terminal 1 (Chạy đồng thời HTTP/3 Server + HTTP/1.1 Server):
// cargo run -- server
// Terminal 2 (Chạy Benchmark 100 request song song — nên chạy với --release để thấy tốc độ thực tế):
// cargo run --release -- bench 100

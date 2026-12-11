// Sang Bước 2: Truyền file thực tế qua QUIC Stream + Kiểm tra toàn vẹn bằng blake3 + Đo tốc độ (MB/s).

// Ở bước này, ta thiết kế giao thức nhị phân gọn nhẹ (Streaming, không nạp cả file vào RAM nên gửi file vài GB vẫn tốn chưa tới 1 MB bộ nhớ):
// Header nhị phân đầu luồng (48 bytes + tên file):[Magic "QBEAM1" (6B)] | [Độ dài tên (2B u16)] | [Tên file UTF-8] | [Kích thước file (8B u64)] | [Mã băm BLAKE3 (32B)]

// Đầu gửi (send): Băm blake3 toàn bộ file trước, bắn Header rồi bơm từng khối 64 KB xuống QUIC stream, sau đó chờ đầu nhận xác nhận khớp mã băm.
// Đầu nhận (recv): Đọc đúng cấu trúc Header, làm sạch tên file (chống lỗi ghi đè đường dẫn lạ), vừa ghi file xuống thư mục received_files vừa tính blake3 song song. Nếu sai mã băm $\rightarrow$ tự xóa file hỏng và báo lỗi.

#![allow(deprecated)]

use quinn::{ClientConfig, Endpoint, ServerConfig};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, SignatureScheme};
use std::env;
use std::net::SocketAddr;
use std::path::{Path, PathBuf}; // [MỚI] Xử lý đường dẫn và trích xuất tên file an toàn
use std::sync::Arc;
use std::time::Instant; // [MỚI] Đo thời gian truyền để tính tốc độ MB/s
use tokio::fs::{self, File}; // [MỚI] Đọc/ghi file bất đồng bộ không chặn runtime
use tokio::io::{AsyncReadExt, AsyncWriteExt}; // [MỚI] Các hàm .read() và .write_all() cho File

const DEFAULT_ADDR: &str = "127.0.0.1:15000";
const DEFAULT_SAVE_DIR: &str = "received_files"; // [MỚI] Thư mục mặc định lưu file nhận được
const MAGIC_HEADER: &[u8; 6] = b"QBEAM1"; // [MỚI] 6 byte nhận diện giao thức quic-beam v1
const IO_CHUNK_SIZE: usize = 64 * 1024; // [MỚI] Kích thước bộ đệm đọc/ghi đĩa mỗi lần (64 KB)

// =========================================================================
// KHỐI 1: CẤU HÌNH TLS 1.3 CHO SERVER & CLIENT (GIỮ NGUYÊN TỪ BƯỚC 1)
// =========================================================================
fn build_server_config() -> Result<ServerConfig, Box<dyn std::error::Error>> {
    let certified = rcgen::generate_simple_self_signed(vec!["localhost".into()])?;
    let cert_der: CertificateDer<'static> = certified.cert.der().clone();
    let key_der = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(
        certified.key_pair.serialize_der(),
    ));
    Ok(ServerConfig::with_single_cert(vec![cert_der], key_der)?)
}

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
// KHỐI 2 [MỚI]: HÀM TIỆN ÍCH BĂM BLAKE3 & TÍNH TỐC ĐỘ MB/s
// =========================================================================

// [MỚI] Tính mã băm BLAKE3 (32 bytes) của file bằng cách đọc từng khối 64 KB (không ngốn RAM)
async fn hash_file_blake3(path: &Path) -> Result<([u8; 32], u64), std::io::Error> {
    let mut file = File::open(path).await?; // Mở file bất đồng bộ
    let mut hasher = blake3::Hasher::new(); // Khởi tạo bộ băm BLAKE3 siêu tốc (tận dụng SIMD)
    let mut buf = vec![0u8; IO_CHUNK_SIZE]; // Cấp phát bộ đệm 64 KB
    let mut total_bytes: u64 = 0;

    loop {
        let n = file.read(&mut buf).await?; // Đọc tối đa 64 KB từ đĩa
        if n == 0 {
            break; // Đã đọc tới cuối file (EOF)
        }
        hasher.update(&buf[..n]); // Nạp khối dữ liệu vừa đọc vào bộ băm
        total_bytes += n as u64;
    }

    let digest = hasher.finalize(); // Chốt kết quả băm 256-bit (32 bytes)
    Ok((*digest.as_bytes(), total_bytes))
}

// [MỚI] Tính tốc độ truyền theo đơn vị Megabyte/giây (MB/s)
fn calc_mb_per_sec(bytes: u64, elapsed_secs: f64) -> f64 {
    if elapsed_secs <= 0.0 {
        return 0.0;
    }
    (bytes as f64 / (1024.0 * 1024.0)) / elapsed_secs
}

// =========================================================================
// KHỐI 3 [CẬP NHẬT]: RECEIVER — NHẬN STREAM FILE, GHI ĐĨA & KIỂM TRA BLAKE3
// =========================================================================
async fn handle_incoming_file(
    mut send: quinn::SendStream,
    mut recv: quinn::RecvStream,
    save_dir: &Path,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    // 1. Đọc 6 byte Magic Header ("QBEAM1")
    let mut magic = [0u8; 6];
    recv.read_exact(&mut magic).await?;
    if &magic != MAGIC_HEADER {
        let _ = send.write_all(b"ERR:INVALID_MAGIC").await;
        let _ = send.finish();
        return Err("Sai Magic Header".into());
    }

    // 2. Đọc độ dài tên file (2 byte u16 Big-Endian) và chuỗi tên file
    let mut name_len_buf = [0u8; 2];
    recv.read_exact(&mut name_len_buf).await?;
    let name_len = u16::from_be_bytes(name_len_buf) as usize;

    let mut name_buf = vec![0u8; name_len];
    recv.read_exact(&mut name_buf).await?;
    let raw_name = String::from_utf8_lossy(&name_buf);

    // [MỚI] Lọc chỉ lấy tên file gốc (chống tấn công Path Traversal kiểu "../../evil.exe")
    let safe_name = Path::new(raw_name.as_ref())
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("received.bin");

    // 3. Đọc kích thước file (8 byte u64 Big-Endian) và 32 byte mã băm BLAKE3 kỳ vọng
    let mut size_buf = [0u8; 8];
    recv.read_exact(&mut size_buf).await?;
    let file_size = u64::from_be_bytes(size_buf);

    let mut expected_hash = [0u8; 32];
    recv.read_exact(&mut expected_hash).await?;

    // 4. Tạo file đích và stream dữ liệu từ QUIC xuống đĩa đồng thời tính BLAKE3
    let out_path = save_dir.join(safe_name);
    let mut out_file = File::create(&out_path).await?;
    let mut hasher = blake3::Hasher::new(); // Băm song song ngay khi nhận từng gói mạng
    let mut buf = vec![0u8; IO_CHUNK_SIZE];
    let mut received: u64 = 0;
    let start = Instant::now(); // Bắt đầu bấm giờ nhận file

    while received < file_size {
        let max_to_read = ((file_size - received) as usize).min(buf.len());
        match recv.read(&mut buf[..max_to_read]).await? {
            Some(n) if n > 0 => {
                out_file.write_all(&buf[..n]).await?; // Ghi khối byte xuống đĩa
                hasher.update(&buf[..n]); // Cập nhật mã băm BLAKE3 thực tế
                received += n as u64;
            }
            _ => break, // Stream kết thúc sớm trước khi đủ `file_size`
        }
    }
    out_file.flush().await?; // Xả toàn bộ bộ đệm xuống ổ cứng

    // 5. Đối chiếu kích thước và mã băm BLAKE3
    let actual_digest = hasher.finalize();
    let elapsed = start.elapsed().as_secs_f64();

    if received == file_size && actual_digest.as_bytes() == &expected_hash {
        let speed = calc_mb_per_sec(file_size, elapsed);
        let hex_hash = actual_digest.to_hex();
        println!(
            "[RECV] [OK] '{}' ({} bytes) | Toc do: {:.2} MB/s | BLAKE3: {}",
            out_path.display(),
            file_size,
            speed,
            hex_hash
        );
        let reply = format!("OK:{}", hex_hash);
        send.write_all(reply.as_bytes()).await?;
    } else {
        // [MỚI] Xóa ngay file lỗi/thiếu byte để không để lại rác trên ổ cứng
        let _ = fs::remove_file(&out_path).await;
        eprintln!(
            "[RECV] [LOI TOAN VEN] '{}' (nhan {}/{} bytes, sai BLAKE3)",
            safe_name, received, file_size
        );
        send.write_all(b"ERR:HASH_OR_SIZE_MISMATCH").await?;
    }

    send.finish()?; // Đóng chiều gửi phản hồi
    let _ = send.stopped().await; // Chờ Sender nhận xong xác nhận mới thả stream
    Ok(())
}

async fn run_receiver(bind_addr: SocketAddr, save_dir: PathBuf) -> Result<(), Box<dyn std::error::Error>> {
    fs::create_dir_all(&save_dir).await?; // [MỚI] Tự tạo thư mục lưu file nếu chưa tồn tại
    let server_config = build_server_config()?;
    let endpoint = Endpoint::server(server_config, bind_addr)?;
    println!(
        "[quic-beam RECV] Dang lang nghe tai {} (luu file vao './{}')...",
        bind_addr,
        save_dir.display()
    );

    while let Some(incoming) = endpoint.accept().await {
        let dir_clone = save_dir.clone();
        tokio::spawn(async move {
            let conn = match incoming.await {
                Ok(c) => c,
                Err(e) => {
                    eprintln!("[RECV] Bat tay QUIC loi: {}", e);
                    return;
                }
            };
            println!("[RECV] (+) Ket noi P2P tu {}", conn.remote_address());

            while let Ok((send, recv)) = conn.accept_bi().await {
                if let Err(e) = handle_incoming_file(send, recv, &dir_clone).await {
                    eprintln!("[RECV] Luong ket thuc: {}", e);
                }
            }
        });
    }
    Ok(())
}

// =========================================================================
// KHỐI 4 [CẬP NHẬT]: SENDER — BĂM FILE, GỬI HEADER + STREAM & ĐO TỐC ĐỘ
// =========================================================================
async fn run_sender(target_addr: SocketAddr, file_path: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let file_name = file_path
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or("Duong dan file khong hop le")?;
    let name_bytes = file_name.as_bytes();
    if name_bytes.len() > u16::MAX as usize {
        return Err("Ten file qua dai (toi da 65535 bytes)".into());
    }

    // 1. Tính mã băm BLAKE3 trước khi gửi
    println!("[SEND] Dang tinh ma bam BLAKE3 cho '{}'...", file_name);
    let (expected_hash, file_size) = hash_file_blake3(file_path).await?;
    println!(
        "[SEND] Kich thuoc: {} bytes | BLAKE3: {}",
        file_size,
        blake3::Hash::from(expected_hash).to_hex()
    );

    // 2. Kết nối QUIC/TLS 1.3 tới Receiver
    let mut endpoint = Endpoint::client("0.0.0.0:0".parse()?)?;
    endpoint.set_default_client_config(build_client_config()?);

    let conn = endpoint.connect(target_addr, "localhost")?.await?;
    let (mut send, mut recv) = conn.open_bi().await?;

    // 3. Đóng gói và gửi Header nhị phân (Magic + NameLen + Name + FileSize + Blake3Hash)
    let mut header = Vec::with_capacity(6 + 2 + name_bytes.len() + 8 + 32);
    header.extend_from_slice(MAGIC_HEADER);
    header.extend_from_slice(&(name_bytes.len() as u16).to_be_bytes());
    header.extend_from_slice(name_bytes);
    header.extend_from_slice(&file_size.to_be_bytes());
    header.extend_from_slice(&expected_hash);

    let start = Instant::now(); // Bắt đầu bấm giờ truyền mạng
    send.write_all(&header).await?;

    // 4. Mở file và bơm từng khối 64 KB xuống QUIC Stream
    let mut file = File::open(file_path).await?;
    let mut buf = vec![0u8; IO_CHUNK_SIZE];
    loop {
        let n = file.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        send.write_all(&buf[..n]).await?;
    }
    send.finish()?; // Báo cho Receiver biết đã gửi xong toàn bộ dữ liệu

    // 5. Đọc xác nhận kiểm tra toàn vẹn từ Receiver và in tốc độ truyền
    let resp = recv.read_to_end(4096).await?;
    let elapsed = start.elapsed().as_secs_f64();
    let speed = calc_mb_per_sec(file_size, elapsed);
    let resp_str = String::from_utf8_lossy(&resp);

    println!(
        "[SEND] Hoan tat sau {:.3}s | Toc do: {:.2} MB/s | Phan hoi: {}",
        elapsed, speed, resp_str
    );

    conn.close(0u32.into(), b"done");
    endpoint.wait_idle().await;
    Ok(())
}

// =========================================================================
// KHỐI 5: MAIN — ĐIỀU PHỐI CLI `recv` VÀ `send`
// =========================================================================
#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let _ = rustls::crypto::ring::default_provider().install_default();

    let args: Vec<String> = env::args().collect();
    match args.get(1).map(|s| s.as_str()) {
        Some("recv") => {
            let addr: SocketAddr = args.get(2).map(|s| s.as_str()).unwrap_or(DEFAULT_ADDR).parse()?;
            let save_dir = PathBuf::from(args.get(3).map(|s| s.as_str()).unwrap_or(DEFAULT_SAVE_DIR));
            run_receiver(addr, save_dir).await?;
        }
        Some("send") => {
            let addr: SocketAddr = args.get(2).map(|s| s.as_str()).unwrap_or(DEFAULT_ADDR).parse()?;
            let Some(file_arg) = args.get(3) else {
                println!("Thieu duong dan file! Vi du: cargo run -- send 127.0.0.1:15000 test.bin");
                return Ok(());
            };
            run_sender(addr, Path::new(file_arg)).await?;
        }
        _ => {
            println!("Cach dung quic-beam (Buoc 2):");
            println!("  Receiver : cargo run -- recv [ip:port] [thu_muc_luu]");
            println!("  Sender   : cargo run -- send <ip:port> <duong_dan_file>");
        }
    }
    Ok(())
}

// Test thực chiến Bước 2 với file giả lập 50 MB:
// Cửa sổ 1 (Receiver):

// PowerShell


// cargo run -- recv
// Cửa sổ 2 (Tạo file nhị phân 50 MB ngẫu nhiên và bắn qua QUIC):

// PowerShell


// # Tạo file test_50mb.bin (50 MB)
// $fs = [System.IO.File]::Create("test_50mb.bin")
// $fs.SetLength(50MB)
// $fs.Close()

// # Truyền qua QUIC (nên chạy --release để thấy tốc độ thật của BLAKE3 + QUIC)
// cargo run --release -- send 127.0.0.1:15000 test_50mb.bin

// # Kiểm tra file đã nằm trong .\received_files\test_50mb.bin
// Get-Item .\received_files\test_50mb.bin
// Chạy thử xong báo mình để sang Bước 3: Chia file thành các Chunk cố định (1 MB) và mở nhiều QUIC Stream song song (Multiplexing)!
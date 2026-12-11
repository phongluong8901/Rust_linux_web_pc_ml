// Sang Bước 3: Chia file thành các Chunk 1 MB + Truyền song song trên nhiều QUIC Stream (Multiplexing) & Kiểm tra BLAKE3 từng Chunk.
// Kiến trúc luồng dữ liệu Bước 3 (chuẩn bị sẵn nền cho Resume ở Bước 4):
// Control Stream (1 Bi-directional Stream):

// Đầu gửi bắn Manifest: Magic "QBEAM2" + tên file + kích thước file + kích thước chunk (1 MB) + số lượng chunk + BLAKE3 tổng + danh sách BLAKE3 của từng chunk.

// Đầu nhận tạo sẵn file đích với kích thước file_size (set_len) và phản hồi "READY".

// Data Streams (8 Uni-directional Streams chạy song song qua Semaphore + JoinSet):

// Mỗi stream gửi độc lập 1 chunk: [chunk_index (4B)] | [chunk_len (4B)] | [chunk_data].

// Đầu nhận đón song song các stream, đối chiếu BLAKE3 của đúng chunk đó rồi seek tới đúng vị trí chunk_index * chunk_size để ghi xuống đĩa (loại bỏ hoàn toàn Head-of-Line blocking).

#![allow(deprecated)]

use quinn::{ClientConfig, Endpoint, ServerConfig};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, SignatureScheme};
use std::env;
use std::io::SeekFrom; // [MỚI] Di chuyển con trỏ ghi file tới đúng vị trí offset của từng chunk
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering}; // [MỚI] Bộ đếm nguyên tử số chunk đã ghi thành công
use std::sync::Arc;
use std::time::Instant;
use tokio::fs::{self, File};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt}; // [MỚI] Thêm AsyncSeekExt để dùng hàm .seek()
use tokio::sync::{Mutex, Semaphore}; // [MỚI] Mutex đồng bộ ghi file; Semaphore giới hạn 8 stream song song
use tokio::task::JoinSet; // [MỚI] Quản lý và chờ hàng loạt task gửi/nhận chunk hoàn tất

const DEFAULT_ADDR: &str = "127.0.0.1:15000";
const DEFAULT_SAVE_DIR: &str = "received_files";
const MAGIC_HEADER: &[u8; 6] = b"QBEAM2"; // [MỚI] Nâng phiên bản giao thức lên QBEAM2 (hỗ trợ multi-stream chunk)
const IO_CHUNK_SIZE: usize = 64 * 1024;
const CHUNK_SIZE: u32 = 1024 * 1024; // [MỚI] Kích thước mỗi mảnh file truyền song song = 1 MB
const MAX_CONCURRENT_STREAMS: usize = 8; // [MỚI] Số luồng QUIC mở song song tối đa cùng lúc

// =========================================================================
// KHỐI 1: CẤU HÌNH TLS 1.3 CHO SERVER & CLIENT (GIỮ NGUYÊN)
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
// KHỐI 2 [CẬP NHẬT]: LẬP MANIFEST (BĂM TỔNG + BĂM TỪNG CHUNK 1 MB)
// =========================================================================
struct FileManifest {
    file_size: u64,
    file_hash: [u8; 32],        // Mã băm BLAKE3 toàn bộ file
    chunk_hashes: Vec<[u8; 32]>, // [MỚI] Danh sách mã băm BLAKE3 của từng chunk 1 MB
}

// [MỚI] Quét file 1 lượt duy nhất để vừa tính hash tổng, vừa tính hash cho từng chunk 1 MB
async fn build_file_manifest(path: &Path, chunk_size: u32) -> Result<FileManifest, std::io::Error> {
    let mut file = File::open(path).await?;
    let mut file_hasher = blake3::Hasher::new(); // Bộ băm cho toàn bộ file
    let mut chunk_hashes = Vec::new();
    let mut buf = vec![0u8; chunk_size as usize];
    let mut file_size: u64 = 0;

    loop {
        let mut filled = 0;
        // Đọc cho đủ 1 chunk (1 MB) hoặc tới khi chạm cuối file (EOF)
        while filled < buf.len() {
            let n = file.read(&mut buf[filled..]).await?;
            if n == 0 {
                break;
            }
            filled += n;
        }
        if filled == 0 {
            break; // Hết file
        }

        file_hasher.update(&buf[..filled]); // Nạp vào bộ băm tổng
        chunk_hashes.push(*blake3::hash(&buf[..filled]).as_bytes()); // [MỚI] Băm riêng chunk này và lưu lại
        file_size += filled as u64;
    }

    Ok(FileManifest {
        file_size,
        file_hash: *file_hasher.finalize().as_bytes(),
        chunk_hashes,
    })
}

// [MỚI] Đọc lại file đích từ đĩa để kiểm tra mã băm tổng cuối cùng
async fn verify_full_file_hash(path: &Path) -> Result<[u8; 32], std::io::Error> {
    let mut file = File::open(path).await?;
    let mut hasher = blake3::Hasher::new();
    let mut buf = vec![0u8; IO_CHUNK_SIZE];
    loop {
        let n = file.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(*hasher.finalize().as_bytes())
}

fn calc_mb_per_sec(bytes: u64, elapsed_secs: f64) -> f64 {
    if elapsed_secs <= 0.0 {
        return 0.0;
    }
    (bytes as f64 / (1024.0 * 1024.0)) / elapsed_secs
}

// =========================================================================
// KHỐI 3 [CẬP NHẬT]: RECEIVER — NHẬN MANIFEST & GHI SONG SONG NHIỀU CHUNK
// =========================================================================

// [MỚI] Xử lý 1 luồng Uni-directional mang dữ liệu của 1 chunk duy nhất
async fn receive_single_chunk(
    mut recv: quinn::RecvStream,
    out_file: Arc<Mutex<File>>,
    chunk_hashes: Arc<Vec<[u8; 32]>>,
    chunk_size: u64,
    completed: Arc<AtomicU32>,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    // 1. Đọc chỉ số chunk (4B u32) và độ dài thực tế của chunk (4B u32)
    let mut hdr = [0u8; 8];
    recv.read_exact(&mut hdr).await?;
    let chunk_idx = u32::from_be_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]);
    let chunk_len = u32::from_be_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]) as usize;

    let expected_hash = chunk_hashes
        .get(chunk_idx as usize)
        .ok_or("Chi so chunk vuot qua pham vi")?;
    if chunk_len > chunk_size as usize {
        return Err("Kich thuoc chunk vuot qua gioi han".into());
    }

    // 2. Đọc toàn bộ dữ liệu của chunk này vào bộ đệm 1 MB
    let mut data = vec![0u8; chunk_len];
    recv.read_exact(&mut data).await?;

    // 3. Kiểm tra mã băm BLAKE3 riêng của chunk trước khi chạm vào ổ cứng
    let actual_hash = blake3::hash(&data);
    if actual_hash.as_bytes() != expected_hash {
        return Err(format!("Chunk #{} bi sai ma bam BLAKE3!", chunk_idx).into());
    }

    // 4. Khóa file, nhảy con trỏ tới đúng vị trí offset (chunk_idx * chunk_size) và ghi xuống đĩa
    let offset = (chunk_idx as u64) * chunk_size;
    {
        let mut f = out_file.lock().await;
        f.seek(SeekFrom::Start(offset)).await?;
        f.write_all(&data).await?;
    }

    completed.fetch_add(1, Ordering::Relaxed); // Tăng bộ đếm chunk hợp lệ
    Ok(())
}

async fn handle_p2p_session(
    conn: quinn::Connection,
    save_dir: &Path,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    // 1. Chấp nhận Control Stream (Bi-directional) đầu tiên từ Sender
    let (mut ctrl_send, mut ctrl_recv) = conn.accept_bi().await?;

    let mut magic = [0u8; 6];
    ctrl_recv.read_exact(&mut magic).await?;
    if &magic != MAGIC_HEADER {
        let _ = ctrl_send.write_all(b"ERR:INVALID_MAGIC").await;
        let _ = ctrl_send.finish();
        return Err("Sai Magic Header".into());
    }

    // 2. Đọc tên file an toàn
    let mut name_len_buf = [0u8; 2];
    ctrl_recv.read_exact(&mut name_len_buf).await?;
    let name_len = u16::from_be_bytes(name_len_buf) as usize;
    let mut name_buf = vec![0u8; name_len];
    ctrl_recv.read_exact(&mut name_buf).await?;
    let raw_name = String::from_utf8_lossy(&name_buf);
    let safe_name = Path::new(raw_name.as_ref())
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("received.bin");

    // 3. Đọc file_size (8B), chunk_size (4B), num_chunks (4B), file_hash (32B) và danh sách chunk_hashes
    let mut meta_buf = [0u8; 48];
    ctrl_recv.read_exact(&mut meta_buf).await?;
    let file_size = u64::from_be_bytes(meta_buf[0..8].try_into().unwrap());
    let chunk_size = u32::from_be_bytes(meta_buf[8..12].try_into().unwrap());
    let num_chunks = u32::from_be_bytes(meta_buf[12..16].try_into().unwrap());
    let mut expected_file_hash = [0u8; 32];
    expected_file_hash.copy_from_slice(&meta_buf[16..48]);

    let mut chunk_hashes = Vec::with_capacity(num_chunks as usize);
    for _ in 0..num_chunks {
        let mut h = [0u8; 32];
        ctrl_recv.read_exact(&mut h).await?;
        chunk_hashes.push(h);
    }

    // 4. Cấp phát sẵn kích thước file đích trên ổ cứng để nhiều luồng có thể seek & ghi song song
    let out_path = save_dir.join(safe_name);
    let file = File::create(&out_path).await?;
    file.set_len(file_size).await?; // [MỚI] Đặt trước dung lượng file đích
    let shared_file = Arc::new(Mutex::new(file));
    let shared_hashes = Arc::new(chunk_hashes);
    let completed = Arc::new(AtomicU32::new(0));

    println!(
        "[RECV] Bat dau nhan '{}' ({} bytes | {} chunks x {} KB)...",
        safe_name,
        file_size,
        num_chunks,
        chunk_size / 1024
    );

    // 5. Báo "READY" trên Control Stream để Sender bắt đầu bắn 8 luồng chunk song song
    let start = Instant::now();
    ctrl_send.write_all(b"READY").await?;

    // 6. Vòng lặp đón đồng thời các Uni-directional Stream (mỗi stream = 1 chunk) cho tới khi nhận tín hiệu "DONE"
    let mut chunk_tasks = JoinSet::new();
    let mut done_sig = [0u8; 4];

    loop {
        tokio::select! {
            uni = conn.accept_uni() => { // Có 1 stream chunk mới bay tới
                let recv_stream = uni?;
                let f_c = Arc::clone(&shared_file);
                let h_c = Arc::clone(&shared_hashes);
                let c_c = Arc::clone(&completed);
                chunk_tasks.spawn(async move {
                    receive_single_chunk(recv_stream, f_c, h_c, chunk_size as u64, c_c).await
                });
            }
            res = ctrl_recv.read_exact(&mut done_sig) => { // Sender báo "DONE" sau khi bắn xong mọi chunk
                res?;
                break;
            }
        }
    }

    // Đợi toàn bộ task ghi chunk đang chạy nốt hoàn tất và kiểm tra lỗi
    while let Some(res) = chunk_tasks.join_next().await {
        res??;
    }
    shared_file.lock().await.flush().await?; // Xả toàn bộ dữ liệu xuống ổ cứng

    // 7. Đối chiếu số chunk và mã băm BLAKE3 toàn bộ file
    let done_count = completed.load(Ordering::Relaxed);
    let actual_file_hash = verify_full_file_hash(&out_path).await?;
    let elapsed = start.elapsed().as_secs_f64();

    if done_count == num_chunks && actual_file_hash == expected_file_hash {
        let speed = calc_mb_per_sec(file_size, elapsed);
        let hex_hash = blake3::Hash::from(actual_file_hash).to_hex();
        println!(
            "[RECV] [OK] '{}' ({}/{} chunks) | Toc do: {:.2} MB/s | BLAKE3: {}",
            out_path.display(),
            done_count,
            num_chunks,
            speed,
            hex_hash
        );
        ctrl_send.write_all(format!("OK:{}", hex_hash).as_bytes()).await?;
    } else {
        let _ = fs::remove_file(&out_path).await;
        eprintln!(
            "[RECV] [LOI TOAN VEN] '{}' ({}/{} chunks)",
            safe_name, done_count, num_chunks
        );
        ctrl_send.write_all(b"ERR:INTEGRITY_FAILED").await?;
    }

    ctrl_send.finish()?;
    let _ = ctrl_send.stopped().await;
    Ok(())
}

async fn run_receiver(bind_addr: SocketAddr, save_dir: PathBuf) -> Result<(), Box<dyn std::error::Error>> {
    fs::create_dir_all(&save_dir).await?;
    let server_config = build_server_config()?;
    let endpoint = Endpoint::server(server_config, bind_addr)?;
    println!(
        "[quic-beam RECV] Dang lang nghe Multiplexed QUIC tai {} (luu vao './{}')...",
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
            if let Err(e) = handle_p2p_session(conn, &dir_clone).await {
                eprintln!("[RECV] Phien ket thuc: {}", e);
            }
        });
    }
    Ok(())
}

// =========================================================================
// KHỐI 4 [CẬP NHẬT]: SENDER — BẮN SONG SONG TỐI ĐA 8 STREAM CHUNK 1 MB
// =========================================================================

// [MỚI] Đọc đúng 1 chunk từ file tại offset `chunk_idx * chunk_size` và bắn qua 1 Uni-directional Stream riêng
async fn send_single_chunk(
    conn: &quinn::Connection,
    file_path: &Path,
    chunk_idx: u32,
    chunk_size: u32,
    file_size: u64,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let offset = (chunk_idx as u64) * (chunk_size as u64);
    let len = ((file_size - offset).min(chunk_size as u64)) as usize;

    let mut file = File::open(file_path).await?;
    file.seek(SeekFrom::Start(offset)).await?; // Nhảy tới đúng vị trí chunk trên đĩa
    let mut data = vec![0u8; len];
    file.read_exact(&mut data).await?;

    // Mở 1 Uni-directional Stream độc lập trên kết nối QUIC (không nghẽn các stream khác)
    let mut uni_send = conn.open_uni().await?;
    uni_send.write_all(&chunk_idx.to_be_bytes()).await?; // 4 byte chỉ số chunk
    uni_send.write_all(&(len as u32).to_be_bytes()).await?; // 4 byte độ dài chunk
    uni_send.write_all(&data).await?; // Dữ liệu chunk
    uni_send.finish()?; // Đóng chiều gửi stream
    let _ = uni_send.stopped().await; // Chờ Receiver đọc xong trọn vẹn stream này
    Ok(())
}

async fn run_sender(target_addr: SocketAddr, file_path: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let file_name = file_path
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or("Duong dan file khong hop le")?;
    let name_bytes = file_name.as_bytes();
    if name_bytes.len() > u16::MAX as usize {
        return Err("Ten file qua dai".into());
    }

    // 1. Lập Manifest chứa mã băm tổng + danh sách mã băm từng chunk 1 MB
    println!("[SEND] Dang chia chunk ({} KB) va bam BLAKE3 '{}'...", CHUNK_SIZE / 1024, file_name);
    let manifest = build_file_manifest(file_path, CHUNK_SIZE).await?;
    let num_chunks = manifest.chunk_hashes.len() as u32;
    println!(
        "[SEND] {} bytes -> {} chunks | Tong BLAKE3: {}",
        manifest.file_size,
        num_chunks,
        blake3::Hash::from(manifest.file_hash).to_hex()
    );

    // 2. Kết nối QUIC và mở Control Stream (Bi-directional)
    let mut endpoint = Endpoint::client("0.0.0.0:0".parse()?)?;
    endpoint.set_default_client_config(build_client_config()?);
    let conn = endpoint.connect(target_addr, "localhost")?.await?;
    let (mut ctrl_send, mut ctrl_recv) = conn.open_bi().await?;

    // 3. Gửi Manifest trên Control Stream
    let mut header = Vec::with_capacity(6 + 2 + name_bytes.len() + 48 + (num_chunks as usize * 32));
    header.extend_from_slice(MAGIC_HEADER);
    header.extend_from_slice(&(name_bytes.len() as u16).to_be_bytes());
    header.extend_from_slice(name_bytes);
    header.extend_from_slice(&manifest.file_size.to_be_bytes());
    header.extend_from_slice(&CHUNK_SIZE.to_be_bytes());
    header.extend_from_slice(&num_chunks.to_be_bytes());
    header.extend_from_slice(&manifest.file_hash);
    for h in &manifest.chunk_hashes {
        header.extend_from_slice(h);
    }
    ctrl_send.write_all(&header).await?;

    // 4. Chờ Receiver phản hồi "READY"
    let mut ready_buf = [0u8; 5];
    ctrl_recv.read_exact(&mut ready_buf).await?;
    if &ready_buf != b"READY" {
        return Err(format!("Receiver tu choi: {}", String::from_utf8_lossy(&ready_buf)).into());
    }

    // 5. Bắn song song tối đa `MAX_CONCURRENT_STREAMS` (8) chunk cùng lúc
    let start = Instant::now();
    let sem = Arc::new(Semaphore::new(MAX_CONCURRENT_STREAMS));
    let mut set = JoinSet::new();

    for chunk_idx in 0..num_chunks {
        let permit = sem.clone().acquire_owned().await?; // Lấy 1 suất chạy song song (tối đa 8)
        let conn_c = conn.clone();
        let path_c = file_path.to_path_buf();
        let fsize = manifest.file_size;

        set.spawn(async move {
            let _permit = permit; // Tự động trả suất cho Semaphore khi task chạy xong
            send_single_chunk(&conn_c, &path_c, chunk_idx, CHUNK_SIZE, fsize).await
        });
    }

    // Chờ toàn bộ các chunk gửi thành công
    while let Some(res) = set.join_next().await {
        res.map_err(|e| format!("Task panic: {}", e))?
            .map_err(|e| format!("Loi gui chunk: {}", e))?;
    }

    // 6. Gửi tín hiệu "DONE" và đọc xác nhận toàn vẹn từ Receiver
    ctrl_send.write_all(b"DONE").await?;
    ctrl_send.finish()?;

    let resp = ctrl_recv.read_to_end(4096).await?;
    let elapsed = start.elapsed().as_secs_f64();
    let speed = calc_mb_per_sec(manifest.file_size, elapsed);
    println!(
        "[SEND] Hoan tat {} chunks sau {:.3}s | Toc do: {:.2} MB/s | Phan hoi: {}",
        num_chunks,
        elapsed,
        speed,
        String::from_utf8_lossy(&resp)
    );

    conn.close(0u32.into(), b"done");
    endpoint.wait_idle().await;
    Ok(())
}

// =========================================================================
// KHỐI 5: MAIN — ĐIỀU PHỐI CLI `recv` / `send`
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
                println!("Thieu duong dan file! Vi du: cargo run -- send 127.0.0.1:15000 test_50mb.bin");
                return Ok(());
            };
            run_sender(addr, Path::new(file_arg)).await?;
        }
        _ => {
            println!("Cach dung quic-beam (Buoc 3):");
            println!("  Receiver : cargo run -- recv [ip:port] [thu_muc_luu]");
            println!("  Sender   : cargo run -- send <ip:port> <duong_dan_file>");
        }
    }
    Ok(())
}

// Test Bước 3 trên 2 cửa sổ PowerShell:
// Cửa sổ 1 (Receiver):

// PowerShell


// cargo run --release -- recv
// Cửa sổ 2 (Sender — bắn lại file test_50mb.bin qua 8 stream song song):

// PowerShell


// cargo run --release -- send 127.0.0.1:15000 test_50mb.bin
// Chạy thử xong báo mình tốc độ --release mới và để sang Bước 4 (Bước cuối của quic-beam): Resume khi rớt mạng (chỉ gửi nốt những chunk chưa có hoặc sai BLAKE3 trên đầu nhận)!
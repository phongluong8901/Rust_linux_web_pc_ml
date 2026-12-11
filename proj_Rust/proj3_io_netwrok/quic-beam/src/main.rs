// Sang Bước 4 (Bước cuối của quic-beam): Hỗ trợ Resume khi rớt mạng (Chunk-Level Delta Recovery).

// Cơ chế Resume (QBEAM3) hoạt động như sau:
// Ghi qua file tạm .part: Đầu nhận lưu dữ liệu đang truyền vào <tên_file>.part. Chỉ khi đủ 100% chunk và khớp mã BLAKE3 toàn cục thì mới đổi tên thành <tên_file> hoàn chỉnh (nếu rớt mạng giữa chừng, file .part vẫn được giữ lại).

// Đàm phán danh sách Chunk thiếu:

// Sau khi nhận Manifest từ đầu gửi, đầu nhận quét file .part hiện có, kiểm tra BLAKE3 từng mảnh 1 MB xem mảnh nào đã nguyên vẹn và liệt kê các chỉ số chunk còn thiếu (missing_chunks).

// Đầu nhận gửi danh sách missing_chunks này ngược lại trên Control Stream.

// Chỉ truyền bù phần thiếu: Đầu gửi chỉ mở stream bắn đúng các chunk nằm trong missing_chunks thay vì gửi lại từ đầu.

#![allow(deprecated)]

use quinn::{ClientConfig, Endpoint, ServerConfig};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, SignatureScheme};
use std::env;
use std::io::SeekFrom;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::Instant;
use tokio::fs::{self, File, OpenOptions}; // [MỚI] Thêm OpenOptions để mở file `.part` có sẵn mà không xóa nội dung cũ
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use tokio::sync::{Mutex, Semaphore};
use tokio::task::JoinSet;

const DEFAULT_ADDR: &str = "127.0.0.1:15000";
const DEFAULT_SAVE_DIR: &str = "received_files";
const MAGIC_HEADER: &[u8; 6] = b"QBEAM3"; // [MỚI] Nâng phiên bản giao thức lên QBEAM3 (hỗ trợ đàm phán Resume)
const IO_CHUNK_SIZE: usize = 64 * 1024;
const CHUNK_SIZE: u32 = 1024 * 1024;
const MAX_CONCURRENT_STREAMS: usize = 8;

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
// KHỐI 2 [CẬP NHẬT]: MANIFEST, KIỂM TRA TOÀN VẸN & QUÉT CHUNK RESUME
// =========================================================================
struct FileManifest {
    file_size: u64,
    file_hash: [u8; 32],
    chunk_hashes: Vec<[u8; 32]>,
}

async fn build_file_manifest(path: &Path, chunk_size: u32) -> Result<FileManifest, std::io::Error> {
    let mut file = File::open(path).await?;
    let mut file_hasher = blake3::Hasher::new();
    let mut chunk_hashes = Vec::new();
    let mut buf = vec![0u8; chunk_size as usize];
    let mut file_size: u64 = 0;

    loop {
        let mut filled = 0;
        while filled < buf.len() {
            let n = file.read(&mut buf[filled..]).await?;
            if n == 0 {
                break;
            }
            filled += n;
        }
        if filled == 0 {
            break;
        }

        file_hasher.update(&buf[..filled]);
        chunk_hashes.push(*blake3::hash(&buf[..filled]).as_bytes());
        file_size += filled as u64;
    }

    Ok(FileManifest {
        file_size,
        file_hash: *file_hasher.finalize().as_bytes(),
        chunk_hashes,
    })
}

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

// [MỚI] Quét file `.part` hiện có trên đầu nhận để tìm ra danh sách chỉ số các chunk bị thiếu hoặc sai mã BLAKE3
async fn find_missing_chunks(
    part_path: &Path,
    file_size: u64,
    chunk_size: u32,
    chunk_hashes: &[[u8; 32]],
) -> Vec<u32> {
    let num_chunks = chunk_hashes.len() as u32;
    let Ok(mut file) = File::open(part_path).await else {
        return (0..num_chunks).collect(); // Chưa có file `.part` -> cần tải toàn bộ từ 0 tới num_chunks - 1
    };

    let mut missing = Vec::new();
    let mut buf = vec![0u8; chunk_size as usize];

    for (idx, expected_hash) in chunk_hashes.iter().enumerate() {
        let offset = (idx as u64) * (chunk_size as u64);
        let expected_len = ((file_size - offset).min(chunk_size as u64)) as usize;

        // Nhảy tới vị trí chunk `idx` và đọc thử; nếu thiếu byte hoặc sai BLAKE3 thì đưa vào danh sách cần tải lại
        let valid = if file.seek(SeekFrom::Start(offset)).await.is_ok() {
            match file.read_exact(&mut buf[..expected_len]).await {
                Ok(_) => blake3::hash(&buf[..expected_len]).as_bytes() == expected_hash,
                Err(_) => false,
            }
        } else {
            false
        };

        if !valid {
            missing.push(idx as u32);
        }
    }

    missing
}

fn calc_mb_per_sec(bytes: u64, elapsed_secs: f64) -> f64 {
    if elapsed_secs <= 0.0 {
        return 0.0;
    }
    (bytes as f64 / (1024.0 * 1024.0)) / elapsed_secs
}

// =========================================================================
// KHỐI 3 [CẬP NHẬT]: RECEIVER — QUÉT `.part`, GỬI DANH SÁCH THIẾU & GHÉP FILE
// =========================================================================
async fn receive_single_chunk(
    mut recv: quinn::RecvStream,
    out_file: Arc<Mutex<File>>,
    chunk_hashes: Arc<Vec<[u8; 32]>>,
    chunk_size: u64,
    completed: Arc<AtomicU32>,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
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

    let mut data = vec![0u8; chunk_len];
    recv.read_exact(&mut data).await?;

    let actual_hash = blake3::hash(&data);
    if actual_hash.as_bytes() != expected_hash {
        return Err(format!("Chunk #{} bi sai ma bam BLAKE3!", chunk_idx).into());
    }

    let offset = (chunk_idx as u64) * chunk_size;
    {
        let mut f = out_file.lock().await;
        f.seek(SeekFrom::Start(offset)).await?;
        f.write_all(&data).await?;
    }

    completed.fetch_add(1, Ordering::Relaxed);
    Ok(())
}

async fn handle_p2p_session(
    conn: quinn::Connection,
    save_dir: &Path,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let (mut ctrl_send, mut ctrl_recv) = conn.accept_bi().await?;

    let mut magic = [0u8; 6];
    ctrl_recv.read_exact(&mut magic).await?;
    if &magic != MAGIC_HEADER {
        let _ = ctrl_send.write_all(b"ERR:INVALID_MAGIC").await;
        let _ = ctrl_send.finish();
        return Err("Sai Magic Header".into());
    }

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

    let out_path = save_dir.join(safe_name);
    let part_path = save_dir.join(format!("{}.part", safe_name)); // [MỚI] Đường dẫn file tạm khi chưa hoàn tất

    // [MỚI] Quét file `.part` để tìm các chunk còn thiếu (nếu trước đó bị rớt mạng)
    let missing_chunks = find_missing_chunks(&part_path, file_size, chunk_size, &chunk_hashes).await;
    let missing_count = missing_chunks.len() as u32;
    let already_have = num_chunks - missing_count;

    if already_have > 0 {
        println!(
            "[RECV] [RESUME] Phat hien '{}' da co san {}/{} chunks hop le -> chi can nhan them {} chunks!",
            safe_name, already_have, num_chunks, missing_count
        );
    } else {
        println!(
            "[RECV] Bat dau nhan moi '{}' ({} bytes | {} chunks)...",
            safe_name, file_size, num_chunks
        );
    }

    // [MỚI] Mở file `.part` ở chế độ đọc/ghi (KHÔNG dùng truncate để giữ lại các chunk đã hợp lệ)
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .open(&part_path)
        .await?;
    file.set_len(file_size).await?;
    let shared_file = Arc::new(Mutex::new(file));
    let shared_hashes = Arc::new(chunk_hashes);
    let completed = Arc::new(AtomicU32::new(0));

    // [MỚI] Gửi số lượng chunk thiếu (4B) + danh sách từng chỉ số chunk thiếu (4B/chunk) cho Sender
    let mut resume_msg = Vec::with_capacity(4 + (missing_chunks.len() * 4));
    resume_msg.extend_from_slice(&missing_count.to_be_bytes());
    for &idx in &missing_chunks {
        resume_msg.extend_from_slice(&idx.to_be_bytes());
    }
    let start = Instant::now();
    ctrl_send.write_all(&resume_msg).await?;

    // Đón các stream chunk còn thiếu cho tới khi nhận tín hiệu "DONE"
    let mut chunk_tasks = JoinSet::new();
    let mut done_sig = [0u8; 4];

    loop {
        tokio::select! {
            uni = conn.accept_uni() => {
                let recv_stream = uni?;
                let f_c = Arc::clone(&shared_file);
                let h_c = Arc::clone(&shared_hashes);
                let c_c = Arc::clone(&completed);
                chunk_tasks.spawn(async move {
                    receive_single_chunk(recv_stream, f_c, h_c, chunk_size as u64, c_c).await
                });
            }
            res = ctrl_recv.read_exact(&mut done_sig) => {
                res?;
                break;
            }
        }
    }

    while let Some(res) = chunk_tasks.join_next().await {
        res??;
    }
    shared_file.lock().await.flush().await?;
    drop(shared_file); // [MỚI] Đóng hẳn handle file `.part` trước khi đổi tên (bắt buộc trên Windows)

    let done_count = completed.load(Ordering::Relaxed);
    let actual_file_hash = verify_full_file_hash(&part_path).await?;
    let elapsed = start.elapsed().as_secs_f64();

    if done_count == missing_count && actual_file_hash == expected_file_hash {
        // [MỚI] Xóa file đích cũ (nếu có) và đổi tên `.part` -> file hoàn chỉnh
        let _ = fs::remove_file(&out_path).await;
        fs::rename(&part_path, &out_path).await?;

        let transferred_bytes = (missing_count as u64) * (chunk_size as u64);
        let speed = calc_mb_per_sec(transferred_bytes.min(file_size), elapsed);
        let hex_hash = blake3::Hash::from(actual_file_hash).to_hex();
        println!(
            "[RECV] [OK] '{}' (da nhan bu {}/{} chunks) | Toc do: {:.2} MB/s | BLAKE3: {}",
            out_path.display(),
            done_count,
            missing_count,
            speed,
            hex_hash
        );
        ctrl_send.write_all(format!("OK:{}", hex_hash).as_bytes()).await?;
    } else {
        // [MỚI] Giữ nguyên file `.part` để lần chạy sau tiếp tục Resume từ mốc này
        eprintln!(
            "[RECV] [CHUA DU] '{}' (nhan {}/{} chunks thieu) -> Giu lai file .part de Resume lan sau!",
            safe_name, done_count, missing_count
        );
        ctrl_send.write_all(b"ERR:INCOMPLETE_PARTIAL_SAVED").await?;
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
        "[quic-beam RECV] Dang lang nghe QUIC + Resume tai {} (luu vao './{}')...",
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
// KHỐI 4 [CẬP NHẬT]: SENDER — NHẬN DANH SÁCH THIẾU & CHỈ BẮN BÙ CHUNK THIẾU
// =========================================================================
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
    file.seek(SeekFrom::Start(offset)).await?;
    let mut data = vec![0u8; len];
    file.read_exact(&mut data).await?;

    let mut uni_send = conn.open_uni().await?;
    uni_send.write_all(&chunk_idx.to_be_bytes()).await?;
    uni_send.write_all(&(len as u32).to_be_bytes()).await?;
    uni_send.write_all(&data).await?;
    uni_send.finish()?;
    let _ = uni_send.stopped().await;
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

    println!("[SEND] Dang chia chunk ({} KB) va bam BLAKE3 '{}'...", CHUNK_SIZE / 1024, file_name);
    let manifest = build_file_manifest(file_path, CHUNK_SIZE).await?;
    let num_chunks = manifest.chunk_hashes.len() as u32;
    println!(
        "[SEND] {} bytes -> {} chunks | Tong BLAKE3: {}",
        manifest.file_size,
        num_chunks,
        blake3::Hash::from(manifest.file_hash).to_hex()
    );

    let mut endpoint = Endpoint::client("0.0.0.0:0".parse()?)?;
    endpoint.set_default_client_config(build_client_config()?);
    let conn = endpoint.connect(target_addr, "localhost")?.await?;
    let (mut ctrl_send, mut ctrl_recv) = conn.open_bi().await?;

    // Gửi Manifest lên Receiver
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

    // [MỚI] Đọc danh sách các chunk mà Receiver yêu cầu gửi bù
    let mut count_buf = [0u8; 4];
    ctrl_recv.read_exact(&mut count_buf).await?;
    let missing_count = u32::from_be_bytes(count_buf);

    let mut missing_chunks = Vec::with_capacity(missing_count as usize);
    for _ in 0..missing_count {
        let mut idx_buf = [0u8; 4];
        ctrl_recv.read_exact(&mut idx_buf).await?;
        missing_chunks.push(u32::from_be_bytes(idx_buf));
    }

    if missing_count < num_chunks {
        println!(
            "[SEND] [RESUME] Receiver da co {}/{} chunks -> chi gui bu {} chunks con thieu!",
            num_chunks - missing_count,
            num_chunks,
            missing_count
        );
    }

    // [MỚI] Chỉ bắn song song các chunk nằm trong `missing_chunks`
    let start = Instant::now();
    let sem = Arc::new(Semaphore::new(MAX_CONCURRENT_STREAMS));
    let mut set = JoinSet::new();

    for chunk_idx in missing_chunks {
        let permit = sem.clone().acquire_owned().await?;
        let conn_c = conn.clone();
        let path_c = file_path.to_path_buf();
        let fsize = manifest.file_size;

        set.spawn(async move {
            let _permit = permit;
            send_single_chunk(&conn_c, &path_c, chunk_idx, CHUNK_SIZE, fsize).await
        });
    }

    while let Some(res) = set.join_next().await {
        res.map_err(|e| format!("Task panic: {}", e))?
            .map_err(|e| format!("Loi gui chunk: {}", e))?;
    }

    ctrl_send.write_all(b"DONE").await?;
    ctrl_send.finish()?;

    let resp = ctrl_recv.read_to_end(4096).await?;
    let elapsed = start.elapsed().as_secs_f64();
    let sent_bytes = (missing_count as u64) * (CHUNK_SIZE as u64);
    let speed = calc_mb_per_sec(sent_bytes.min(manifest.file_size), elapsed);
    println!(
        "[SEND] Hoan tat ({} chunks da gui) sau {:.3}s | Toc do: {:.2} MB/s | Phan hoi: {}",
        missing_count,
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
            println!("Cach dung quic-beam (Buoc 4 - Hoan chinh):");
            println!("  Receiver : cargo run --release -- recv [ip:port] [thu_muc_luu]");
            println!("  Sender   : cargo run --release -- send <ip:port> <duong_dan_file>");
        }
    }
    Ok(())
}

// Test tính năng Resume trên 2 cửa sổ PowerShell:
// Vì truyền 50 MB trên localhost mất chưa tới 1 giây nên khó bấm Ctrl+C kịp giữa chừng; bạn giả lập trực tiếp tình huống mạng bị rớt sau khi nhận được 20 MB đầu tiên:

// Cửa sổ 1 (Receiver):

// PowerShell


// cargo run --release -- recv
// Cửa sổ 2 (Tạo file .part chứa sẵn 20 MB đầu của test_50mb.bin rồi chạy send):

// PowerShell


// # Cắt đúng 20 MB đầu tiên của test_50mb.bin đặt vào received_files\test_50mb.bin.part
// $all = [System.IO.File]::ReadAllBytes("test_50mb.bin")
// [System.IO.File]::WriteAllBytes("received_files\test_50mb.bin.part", $all[0..(20MB - 1)])

// # Chạy send -> Hệ thống tự nhận diện 20/50 chunks hợp lệ và chỉ truyền bù 30 chunks còn lại!
// cargo run --release -- send 127.0.0.1:15000 test_50mb.bin
// Bạn sẽ thấy cả 2 đầu đều báo:

// [RECV] [RESUME] Phat hien 'test_50mb.bin' da co san 20/50 chunks hop le -> chi can nhan them 30 chunks!

// [SEND] [RESUME] Receiver da co 20/50 chunks -> chi gui bu 30 chunks con thieu!
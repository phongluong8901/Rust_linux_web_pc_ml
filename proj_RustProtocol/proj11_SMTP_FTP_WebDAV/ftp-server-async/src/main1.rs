use std::env; // Đọc tham số dòng lệnh (server / client)
use std::error::Error; // Kiểu lỗi tổng quát Box<dyn Error>
use std::net::{IpAddr, Ipv4Addr, SocketAddr}; // Tạo địa chỉ IP/Port cho lệnh PASV
use std::path::{Component, Path, PathBuf}; // Chuẩn hóa đường dẫn, chống Path Traversal
use tokio::fs; // Đọc thư mục và mở/tạo file bất đồng bộ
use tokio::io::{self, AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

const FTP_ROOT_DIR: &str = "ftp_root"; // Thư mục gốc sandbox của FTP Server
const DEMO_USER: &str = "admin";
const DEMO_PASS: &str = "1234";

// Chuẩn hóa đường dẫn ảo của FTP (vd: "/docs/../a.txt" -> "/a.txt"), không bao giờ thoát ra ngoài root
fn normalize_virtual_path(cwd: &Path, input: &str) -> PathBuf {
    let base = if input.starts_with('/') {
        PathBuf::from("/")
    } else {
        cwd.to_path_buf()
    };

    let mut normalized = PathBuf::from("/");
    for comp in base.join(input).components() {
        match comp {
            Component::RootDir | Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            Component::Normal(seg) => normalized.push(seg),
            Component::Prefix(_) => {}
        }
    }
    normalized
}

// Ánh xạ đường dẫn ảo (vd: "/sub/file.txt") sang đường dẫn thật bên trong `./ftp_root`
fn to_real_path(root: &Path, virtual_path: &Path) -> PathBuf {
    let rel = virtual_path.strip_prefix("/").unwrap_or(virtual_path);
    root.join(rel)
}

// Chấp nhận kết nối Data Channel từ listener đã mở ở bước PASV
async fn accept_data_channel(
    pasv_listener: &mut Option<TcpListener>,
    write_half: &mut tokio::net::tcp::OwnedWriteHalf,
) -> Result<Option<TcpStream>, Box<dyn Error + Send + Sync>> {
    let Some(listener) = pasv_listener.take() else {
        write_half
            .write_all(b"425 Use PASV first.\r\n")
            .await?;
        return Ok(None);
    };

    write_half
        .write_all(b"150 Opening binary mode data connection.\r\n")
        .await?;
    let (data_stream, _) = listener.accept().await?;
    Ok(Some(data_stream))
}

// =========================================================================
// 1. FTP SERVER ASYNC (Control Channel + Passive Data Channel)
// =========================================================================
async fn handle_ftp_client(
    stream: TcpStream,
    root_dir: PathBuf,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let peer = stream.peer_addr()?;
    let local_ip = match stream.local_addr()?.ip() {
        IpAddr::V4(v4) => v4,
        IpAddr::V6(_) => Ipv4Addr::LOCALHOST,
    };
    println!("[FTP SERVER] Ket noi moi tu {peer}");

    let (read_half, mut write_half) = stream.into_split();
    let mut reader = BufReader::new(read_half);

    // Banner 220 bắt buộc của giao thức FTP
    write_half
        .write_all(b"220 Rust Async FTP Server Ready.\r\n")
        .await?;

    let mut username: Option<String> = None;
    let mut logged_in = false;
    let mut cwd = PathBuf::from("/"); // Thư mục hiện tại (ảo) của phiên
    let mut pasv_listener: Option<TcpListener> = None; // Cổng Data Channel chờ Client nối vào
    let mut line = String::new();

    loop {
        line.clear();
        let n = reader.read_line(&mut line).await?;
        if n == 0 {
            break; // Client đóng kết nối Control
        }

        let trimmed = line.trim_end_matches(&['\r', '\n'][..]);
        if trimmed.is_empty() {
            continue;
        }

        let (cmd_raw, arg) = match trimmed.split_once(' ') {
            Some((c, a)) => (c, a.trim()),
            None => (trimmed, ""),
        };
        let cmd = cmd_raw.to_ascii_uppercase();
        println!("[FTP <- {peer}] {cmd} {arg}");

        match cmd.as_str() {
            "USER" => {
                username = Some(arg.to_string());
                logged_in = false;
                write_half
                    .write_all(b"331 User name okay, need password.\r\n")
                    .await?;
            }

            "PASS" => {
                if username.as_deref() == Some(DEMO_USER) && arg == DEMO_PASS {
                    logged_in = true;
                    write_half
                        .write_all(b"230 User logged in, proceed.\r\n")
                        .await?;
                } else {
                    write_half
                        .write_all(b"530 Login incorrect (dung admin / 1234).\r\n")
                        .await?;
                }
            }

            "SYST" => {
                write_half.write_all(b"215 UNIX Type: L8\r\n").await?;
            }

            "TYPE" => {
                // Chấp nhận cả ASCII (A) và Binary (I)
                write_half.write_all(b"200 Type set to I.\r\n").await?;
            }

            "PWD" => {
                if !logged_in {
                    write_half.write_all(b"530 Please login first.\r\n").await?;
                    continue;
                }
                let resp = format!("257 \"{}\" is current directory.\r\n", cwd.display());
                write_half.write_all(resp.as_bytes()).await?;
            }

            "CWD" => {
                if !logged_in {
                    write_half.write_all(b"530 Please login first.\r\n").await?;
                    continue;
                }
                let next_virtual = normalize_virtual_path(&cwd, arg);
                let next_real = to_real_path(&root_dir, &next_virtual);
                if next_real.is_dir() {
                    cwd = next_virtual;
                    write_half
                        .write_all(b"250 Directory successfully changed.\r\n")
                        .await?;
                } else {
                    write_half
                        .write_all(b"550 Failed to change directory.\r\n")
                        .await?;
                }
            }

            // PASV: Mở 1 cổng TCP ngẫu nhiên cho Data Channel và báo (h1,h2,h3,h4,p1,p2) cho Client
            "PASV" => {
                if !logged_in {
                    write_half.write_all(b"530 Please login first.\r\n").await?;
                    continue;
                }
                let listener = TcpListener::bind((local_ip, 0)).await?;
                let port = listener.local_addr()?.port();
                let octets = local_ip.octets();
                let p1 = port / 256;
                let p2 = port % 256;
                pasv_listener = Some(listener);

                let resp = format!(
                    "227 Entering Passive Mode ({},{},{},{},{},{}).\r\n",
                    octets[0], octets[1], octets[2], octets[3], p1, p2
                );
                write_half.write_all(resp.as_bytes()).await?;
            }

            // LIST: Đẩy danh sách tệp/thư mục qua Data Channel
            "LIST" => {
                if !logged_in {
                    write_half.write_all(b"530 Please login first.\r\n").await?;
                    continue;
                }
                let Some(mut data_stream) =
                    accept_data_channel(&mut pasv_listener, &mut write_half).await?
                else {
                    continue;
                };

                let target_virtual = if arg.is_empty() {
                    cwd.clone()
                } else {
                    normalize_virtual_path(&cwd, arg)
                };
                let target_real = to_real_path(&root_dir, &target_virtual);

                let mut listing = String::new();
                if let Ok(mut entries) = fs::read_dir(&target_real).await {
                    while let Ok(Some(entry)) = entries.next_entry().await {
                        if let Ok(meta) = entry.metadata().await {
                            let kind = if meta.is_dir() { "drwxr-xr-x" } else { "-rw-r--r--" };
                            let size = meta.len();
                            let name = entry.file_name().to_string_lossy().to_string();
                            listing.push_str(&format!(
                                "{kind} 1 ftp ftp {size:>10} Jan 01 00:00 {name}\r\n"
                            ));
                        }
                    }
                }

                data_stream.write_all(listing.as_bytes()).await?;
                data_stream.shutdown().await?;
                write_half.write_all(b"226 Directory send OK.\r\n").await?;
            }

            // RETR <file>: Tải tệp từ Server xuống Client qua Data Channel
            "RETR" => {
                if !logged_in {
                    write_half.write_all(b"530 Please login first.\r\n").await?;
                    continue;
                }
                let virtual_file = normalize_virtual_path(&cwd, arg);
                let real_file = to_real_path(&root_dir, &virtual_file);

                match fs::File::open(&real_file).await {
                    Ok(mut file) => {
                        let Some(mut data_stream) =
                            accept_data_channel(&mut pasv_listener, &mut write_half).await?
                        else {
                            continue;
                        };
                        let bytes_sent = io::copy(&mut file, &mut data_stream).await?;
                        data_stream.shutdown().await?;
                        println!("[RETR OK] {} ({bytes_sent} B)", real_file.display());
                        write_half
                            .write_all(b"226 Transfer complete.\r\n")
                            .await?;
                    }
                    Err(_) => {
                        pasv_listener.take();
                        write_half
                            .write_all(b"550 File not found or cannot open.\r\n")
                            .await?;
                    }
                }
            }

            // STOR <file>: Nhận tệp Client upload lên qua Data Channel và lưu vào ./ftp_root
            "STOR" => {
                if !logged_in {
                    write_half.write_all(b"530 Please login first.\r\n").await?;
                    continue;
                }
                let virtual_file = normalize_virtual_path(&cwd, arg);
                let real_file = to_real_path(&root_dir, &virtual_file);

                match fs::File::create(&real_file).await {
                    Ok(mut file) => {
                        let Some(mut data_stream) =
                            accept_data_channel(&mut pasv_listener, &mut write_half).await?
                        else {
                            continue;
                        };
                        let bytes_recv = io::copy(&mut data_stream, &mut file).await?;
                        file.flush().await?;
                        println!("[STOR OK] {} ({bytes_recv} B)", real_file.display());
                        write_half
                            .write_all(b"226 Transfer complete.\r\n")
                            .await?;
                    }
                    Err(_) => {
                        pasv_listener.take();
                        write_half
                            .write_all(b"550 Cannot create file.\r\n")
                            .await?;
                    }
                }
            }

            "QUIT" => {
                write_half.write_all(b"221 Goodbye.\r\n").await?;
                break;
            }

            _ => {
                write_half
                    .write_all(b"502 Command not implemented.\r\n")
                    .await?;
            }
        }
    }

    println!("[FTP CLOSED] Ngat ket noi voi {peer}");
    Ok(())
}

async fn run_server(addr: SocketAddr) -> Result<(), Box<dyn Error>> {
    let root_dir = PathBuf::from(FTP_ROOT_DIR);
    fs::create_dir_all(&root_dir).await?;
    // Tạo sẵn 1 file mẫu để có thể test LIST/RETR ngay
    let welcome = root_dir.join("readme.txt");
    if !welcome.exists() {
        fs::write(&welcome, b"Welcome to Rust Async FTP Server!\r\n").await?;
    }

    let listener = TcpListener::bind(addr).await?;
    println!("[FTP SERVER] Dang lang nghe tai ftp://{addr} (Root: ./{FTP_ROOT_DIR})");
    println!("  Tai khoan mac dinh : {DEMO_USER} / {DEMO_PASS}\n");

    loop {
        let (stream, _) = listener.accept().await?;
        let root_ref = root_dir.clone();
        tokio::spawn(async move {
            if let Err(e) = handle_ftp_client(stream, root_ref).await {
                eprintln!("[FTP ERR] {e}");
            }
        });
    }
}

// =========================================================================
// 2. CLI TEST TÍCH HỢP (Tự động chạy USER -> PASS -> PASV -> STOR -> LIST -> RETR)
// =========================================================================
async fn send_cmd(
    reader: &mut BufReader<tokio::net::tcp::ReadHalf<'_>>,
    write_half: &mut tokio::net::tcp::WriteHalf<'_>,
    cmd: &str,
) -> Result<String, Box<dyn Error>> {
    println!(">>> {cmd}");
    write_half.write_all(format!("{cmd}\r\n").as_bytes()).await?;
    let mut resp = String::new();
    reader.read_line(&mut resp).await?;
    print!("<<< {resp}");
    Ok(resp)
}

// Tách địa chỉ IP:Port từ phản hồi `227 Entering Passive Mode (h1,h2,h3,h4,p1,p2).`
fn parse_pasv_addr(resp: &str) -> Result<SocketAddr, Box<dyn Error>> {
    let start = resp.find('(').ok_or("Khong thay '(' trong phan hoi PASV")?;
    let end = resp.find(')').ok_or("Khong thay ')' trong phan hoi PASV")?;
    let nums: Vec<u16> = resp[start + 1..end]
        .split(',')
        .map(|s| s.trim().parse::<u16>())
        .collect::<Result<Vec<_>, _>>()?;
    if nums.len() != 6 {
        return Err("Phan hoi PASV khong du 6 so".into());
    }
    let ip = Ipv4Addr::new(nums[0] as u8, nums[1] as u8, nums[2] as u8, nums[3] as u8);
    let port = nums[4] * 256 + nums[5];
    Ok(SocketAddr::new(IpAddr::V4(ip), port))
}

async fn run_test_client(addr: SocketAddr) -> Result<(), Box<dyn Error>> {
    let mut ctrl = TcpStream::connect(addr).await?;
    let (read_half, mut write_half) = ctrl.split();
    let mut reader = BufReader::new(read_half);

    // Đọc banner 220
    let mut banner = String::new();
    reader.read_line(&mut banner).await?;
    print!("<<< {banner}");

    send_cmd(&mut reader, &mut write_half, "USER admin").await?;
    send_cmd(&mut reader, &mut write_half, "PASS 1234").await?;
    send_cmd(&mut reader, &mut write_half, "PWD").await?;

    // 1. Test STOR (Upload file mới qua Data Channel)
    let pasv_resp = send_cmd(&mut reader, &mut write_half, "PASV").await?;
    let data_addr = parse_pasv_addr(&pasv_resp)?;
    write_half.write_all(b"STOR upload_test.txt\r\n").await?;
    println!(">>> STOR upload_test.txt");
    let mut data_tx = TcpStream::connect(data_addr).await?;
    let mut line = String::new();
    reader.read_line(&mut line).await?;
    print!("<<< {line}");
    data_tx
        .write_all(b"Du lieu upload qua kenh PASV Data Channel!\r\n")
        .await?;
    data_tx.shutdown().await?;
    drop(data_tx);
    line.clear();
    reader.read_line(&mut line).await?;
    print!("<<< {line}");

    // 2. Test LIST (Liệt kê thư mục qua Data Channel)
    let pasv_resp = send_cmd(&mut reader, &mut write_half, "PASV").await?;
    let data_addr = parse_pasv_addr(&pasv_resp)?;
    write_half.write_all(b"LIST\r\n").await?;
    println!(">>> LIST");
    let mut data_rx = TcpStream::connect(data_addr).await?;
    line.clear();
    reader.read_line(&mut line).await?;
    print!("<<< {line}");
    let mut list_buf = String::new();
    data_rx.read_to_string(&mut list_buf).await?;
    println!("[DATA LIST]\n{list_buf}");
    line.clear();
    reader.read_line(&mut line).await?;
    print!("<<< {line}");

    // 3. Test RETR (Tải lại file vừa upload qua Data Channel)
    let pasv_resp = send_cmd(&mut reader, &mut write_half, "PASV").await?;
    let data_addr = parse_pasv_addr(&pasv_resp)?;
    write_half.write_all(b"RETR upload_test.txt\r\n").await?;
    println!(">>> RETR upload_test.txt");
    let mut data_rx = TcpStream::connect(data_addr).await?;
    line.clear();
    reader.read_line(&mut line).await?;
    print!("<<< {line}");
    let mut file_content = String::new();
    data_rx.read_to_string(&mut file_content).await?;
    println!("[DATA RETR] {}", file_content.trim());
    line.clear();
    reader.read_line(&mut line).await?;
    print!("<<< {line}");

    send_cmd(&mut reader, &mut write_half, "QUIT").await?;
    Ok(())
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = env::args().skip(1).collect();
    let mode = args.first().map(String::as_str).unwrap_or("server");
    let addr: SocketAddr = args
        .get(1)
        .map(String::as_str)
        .unwrap_or("127.0.0.1:2121")
        .parse()?;

    match mode {
        "server" => run_server(addr).await?,
        "client" => run_test_client(addr).await?,
        _ => {
            println!("Cach dung:");
            println!("  1) FTP Server  : cargo run -- server [127.0.0.1:2121]");
            println!("  2) Test Client : cargo run -- client [127.0.0.1:2121]");
        }
    }
    Ok(())
}

// 4. Chạy và kiểm tra trên 2 cửa sổ PowerShell
// Terminal 1 (Khởi động FTP Server trên cổng 2121):
// cargo run -- server
// Terminal 2 (Chạy Client test trọn bộ USER/PASS $\rightarrow$ PASV $\rightarrow$ STOR $\rightarrow$ LIST $\rightarrow$ RETR):
// cargo run -- client
// (Bạn cũng có thể test trực tiếp bằng curl: curl -u admin:1234 ftp://127.0.0.1:2121/ hoặc kết nối bằng FileZilla vào 127.0.0.1 cổng 2121.)

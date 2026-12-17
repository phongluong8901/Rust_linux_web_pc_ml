// Sang Bước 2 (bước cuối của ftp-server-async): bổ sung đầy đủ nhóm lệnh quản lý tệp (MKD, RMD, DELE, RNFR/RNTO) và lệnh REST <offset> để tải tiếp file bị đứt quãng từ vị trí byte bất kỳ.

use std::env;
use std::error::Error;
use std::io::SeekFrom; // [M] Dịch chuyển con trỏ đọc file cho lệnh REST (resume download)
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Component, Path, PathBuf};
use tokio::fs;
use tokio::io::{self, AsyncBufReadExt, AsyncReadExt, AsyncSeekExt, AsyncWriteExt, BufReader}; // [M] Thêm AsyncSeekExt
use tokio::net::{TcpListener, TcpStream};

const FTP_ROOT_DIR: &str = "ftp_root";
const DEMO_USER: &str = "admin";
const DEMO_PASS: &str = "1234";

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

fn to_real_path(root: &Path, virtual_path: &Path) -> PathBuf {
    let rel = virtual_path.strip_prefix("/").unwrap_or(virtual_path);
    root.join(rel)
}

async fn accept_data_channel(
    pasv_listener: &mut Option<TcpListener>,
    write_half: &mut tokio::net::tcp::OwnedWriteHalf,
) -> Result<Option<TcpStream>, Box<dyn Error + Send + Sync>> {
    let Some(listener) = pasv_listener.take() else {
        write_half.write_all(b"425 Use PASV first.\r\n").await?;
        return Ok(None);
    };

    write_half
        .write_all(b"150 Opening binary mode data connection.\r\n")
        .await?;
    let (data_stream, _) = listener.accept().await?;
    Ok(Some(data_stream))
}

// =========================================================================
// 1. FTP SERVER ASYNC (Đầy đủ PASV, LIST, RETR/REST, STOR, MKD/RMD, DELE, RNFR/RNTO)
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

    write_half
        .write_all(b"220 Rust Async FTP Server Ready.\r\n")
        .await?;

    let mut username: Option<String> = None;
    let mut logged_in = false;
    let mut cwd = PathBuf::from("/");
    let mut pasv_listener: Option<TcpListener> = None;
    let mut rename_from: Option<PathBuf> = None; // [M] Lưu đường dẫn nguồn giữa cặp lệnh RNFR -> RNTO
    let mut rest_offset: u64 = 0;                // [M] Vị trí byte bắt đầu đọc tiếp cho lệnh RETR
    let mut line = String::new();

    loop {
        line.clear();
        let n = reader.read_line(&mut line).await?;
        if n == 0 {
            break;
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

            // [M] MKD <dir>: Tạo thư mục mới trong sandbox
            "MKD" => {
                if !logged_in {
                    write_half.write_all(b"530 Please login first.\r\n").await?;
                    continue;
                }
                let vpath = normalize_virtual_path(&cwd, arg);
                let rpath = to_real_path(&root_dir, &vpath);
                match fs::create_dir(&rpath).await {
                    Ok(_) => {
                        let resp = format!("257 \"{}\" created.\r\n", vpath.display());
                        write_half.write_all(resp.as_bytes()).await?;
                    }
                    Err(_) => {
                        write_half
                            .write_all(b"550 Create directory operation failed.\r\n")
                            .await?;
                    }
                }
            }

            // [M] RMD <dir>: Xóa thư mục rỗng (không cho xóa thư mục gốc "/")
            "RMD" => {
                if !logged_in {
                    write_half.write_all(b"530 Please login first.\r\n").await?;
                    continue;
                }
                let vpath = normalize_virtual_path(&cwd, arg);
                if vpath == Path::new("/") {
                    write_half.write_all(b"550 Cannot remove root directory.\r\n").await?;
                    continue;
                }
                let rpath = to_real_path(&root_dir, &vpath);
                match fs::remove_dir(&rpath).await {
                    Ok(_) => {
                        write_half
                            .write_all(b"250 Remove directory operation successful.\r\n")
                            .await?;
                    }
                    Err(_) => {
                        write_half
                            .write_all(b"550 Remove directory operation failed.\r\n")
                            .await?;
                    }
                }
            }

            // [M] DELE <file>: Xóa tệp
            "DELE" => {
                if !logged_in {
                    write_half.write_all(b"530 Please login first.\r\n").await?;
                    continue;
                }
                let vpath = normalize_virtual_path(&cwd, arg);
                let rpath = to_real_path(&root_dir, &vpath);
                match fs::remove_file(&rpath).await {
                    Ok(_) => {
                        write_half.write_all(b"250 Delete operation successful.\r\n").await?;
                    }
                    Err(_) => {
                        write_half.write_all(b"550 Delete operation failed.\r\n").await?;
                    }
                }
            }

            // [M] RNFR <old_name>: Bước 1 của đổi tên tệp/thư mục
            "RNFR" => {
                if !logged_in {
                    write_half.write_all(b"530 Please login first.\r\n").await?;
                    continue;
                }
                let vpath = normalize_virtual_path(&cwd, arg);
                let rpath = to_real_path(&root_dir, &vpath);
                if rpath.exists() && vpath != Path::new("/") {
                    rename_from = Some(rpath);
                    write_half
                        .write_all(b"350 Ready for RNTO.\r\n")
                        .await?;
                } else {
                    rename_from = None;
                    write_half.write_all(b"550 File or directory not found.\r\n").await?;
                }
            }

            // [M] RNTO <new_name>: Bước 2 của đổi tên tệp/thư mục
            "RNTO" => {
                if !logged_in {
                    write_half.write_all(b"530 Please login first.\r\n").await?;
                    continue;
                }
                let Some(src) = rename_from.take() else {
                    write_half.write_all(b"503 RNFR required first.\r\n").await?;
                    continue;
                };
                let dst = to_real_path(&root_dir, &normalize_virtual_path(&cwd, arg));
                match fs::rename(&src, &dst).await {
                    Ok(_) => {
                        write_half.write_all(b"250 Rename successful.\r\n").await?;
                    }
                    Err(_) => {
                        write_half.write_all(b"550 Rename failed.\r\n").await?;
                    }
                }
            }

            // [M] REST <offset>: Đặt vị trí byte bắt đầu cho lần RETR kế tiếp (Resume Download)
            "REST" => {
                if !logged_in {
                    write_half.write_all(b"530 Please login first.\r\n").await?;
                    continue;
                }
                match arg.parse::<u64>() {
                    Ok(offset) => {
                        rest_offset = offset;
                        let resp = format!("350 Restart position accepted ({offset}).\r\n");
                        write_half.write_all(resp.as_bytes()).await?;
                    }
                    Err(_) => {
                        write_half.write_all(b"501 Invalid restart offset.\r\n").await?;
                    }
                }
            }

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

            "RETR" => {
                if !logged_in {
                    write_half.write_all(b"530 Please login first.\r\n").await?;
                    continue;
                }
                let virtual_file = normalize_virtual_path(&cwd, arg);
                let real_file = to_real_path(&root_dir, &virtual_file);
                let start_pos = std::mem::take(&mut rest_offset); // [M] Lấy offset và reset về 0

                match fs::File::open(&real_file).await {
                    Ok(mut file) => {
                        if start_pos > 0 { // [M] Tua con trỏ đọc tới đúng byte REST yêu cầu
                            file.seek(SeekFrom::Start(start_pos)).await?;
                        }
                        let Some(mut data_stream) =
                            accept_data_channel(&mut pasv_listener, &mut write_half).await?
                        else {
                            continue;
                        };
                        let bytes_sent = io::copy(&mut file, &mut data_stream).await?;
                        data_stream.shutdown().await?;
                        println!(
                            "[RETR OK] {} (from={start_pos}, sent={bytes_sent} B)",
                            real_file.display()
                        );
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
// 2. CLI TEST TÍCH HỢP (Kiểm tra trọn bộ STOR -> RNFR/RNTO -> REST/RETR -> DELE -> MKD/RMD)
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

    let mut banner = String::new();
    reader.read_line(&mut banner).await?;
    print!("<<< {banner}");

    send_cmd(&mut reader, &mut write_half, "USER admin").await?;
    send_cmd(&mut reader, &mut write_half, "PASS 1234").await?;

    // 1. Tạo thư mục tạm (MKD)
    send_cmd(&mut reader, &mut write_half, "MKD temp_dir").await?;

    // 2. Upload file (STOR)
    let pasv_resp = send_cmd(&mut reader, &mut write_half, "PASV").await?;
    let data_addr = parse_pasv_addr(&pasv_resp)?;
    write_half.write_all(b"STOR temp_dir/draft.txt\r\n").await?;
    println!(">>> STOR temp_dir/draft.txt");
    let mut data_tx = TcpStream::connect(data_addr).await?;
    let mut line = String::new();
    reader.read_line(&mut line).await?;
    print!("<<< {line}");
    data_tx.write_all(b"0123456789_RESUME_DATA_OK!").await?;
    data_tx.shutdown().await?;
    drop(data_tx);
    line.clear();
    reader.read_line(&mut line).await?;
    print!("<<< {line}");

    // 3. [M] Đổi tên file (RNFR -> RNTO)
    send_cmd(&mut reader, &mut write_half, "RNFR temp_dir/draft.txt").await?;
    send_cmd(&mut reader, &mut write_half, "RNTO temp_dir/final.txt").await?;

    // 4. [M] Tải tiếp từ byte thứ 11 (REST 11 -> RETR)
    send_cmd(&mut reader, &mut write_half, "REST 11").await?;
    let pasv_resp = send_cmd(&mut reader, &mut write_half, "PASV").await?;
    let data_addr = parse_pasv_addr(&pasv_resp)?;
    write_half.write_all(b"RETR temp_dir/final.txt\r\n").await?;
    println!(">>> RETR temp_dir/final.txt (tu byte 11)");
    let mut data_rx = TcpStream::connect(data_addr).await?;
    line.clear();
    reader.read_line(&mut line).await?;
    print!("<<< {line}");
    let mut partial = String::new();
    data_rx.read_to_string(&mut partial).await?;
    println!("[DATA REST RETR] '{partial}'"); // Phải in đúng: 'RESUME_DATA_OK!'
    line.clear();
    reader.read_line(&mut line).await?;
    print!("<<< {line}");

    // 5. [M] Dọn dẹp bằng DELE và RMD
    send_cmd(&mut reader, &mut write_half, "DELE temp_dir/final.txt").await?;
    send_cmd(&mut reader, &mut write_half, "RMD temp_dir").await?;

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

// 2. Chạy và kiểm chứng
// Terminal 1: cargo run -- server
// Terminal 2: cargo run -- client
// (Quan sát [DATA REST RETR] 'RESUME_DATA_OK!' chứng minh REST 11 đã tua chính xác qua 11 byte đầu, và DELE + RMD dọn sạch thư mục tạm.)

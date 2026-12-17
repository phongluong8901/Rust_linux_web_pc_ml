use std::env; // Đọc tham số dòng lệnh (server / client)
use std::error::Error; // Kiểu lỗi tổng quát Box<dyn Error>
use std::net::SocketAddr; // Địa chỉ TCP lắng nghe (mặc định 127.0.0.1:2525)
use std::path::PathBuf; // Đường dẫn thư mục lưu file .eml
use std::sync::atomic::{AtomicU64, Ordering}; // Đánh số thứ tự email duy nhất
use std::time::{SystemTime, UNIX_EPOCH}; // Tạo timestamp đặt tên file .eml
use tokio::fs; // Tạo thư mục và ghi file .eml bất đồng bộ
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

const MAIL_DIR: &str = "mail_inbox";
static NEXT_MAIL_ID: AtomicU64 = AtomicU64::new(1);

// Các trạng thái hợp lệ của phiên giao tiếp SMTP (State Machine chuẩn RFC 5321)
#[derive(Debug, PartialEq, Eq)]
enum SmtpState {
    Connected, // Vừa kết nối, chưa gửi EHLO/HELO
    Greeted,   // Đã gửi EHLO/HELO, sẵn sàng nhận MAIL FROM
    MailFrom,  // Đã có người gửi, chờ ít nhất 1 RCPT TO
    RcptTo,    // Đã có ít nhất 1 người nhận, có thể thêm RCPT TO hoặc vào DATA
}

// Dữ liệu phong bì (Envelope) của bức thư đang được gửi trong phiên
struct MailEnvelope {
    helo_domain: String,
    from: String,
    recipients: Vec<String>,
}

impl MailEnvelope {
    fn new() -> Self {
        Self {
            helo_domain: String::new(),
            from: String::new(),
            recipients: Vec::new(),
        }
    }

    fn reset(&mut self) {
        self.from.clear();
        self.recipients.clear();
    }
}

// Trích xuất địa chỉ email nằm trong cặp dấu `<...>` (hoặc lấy phần sau dấu `:`)
fn extract_address(arg: &str) -> Option<String> {
    let (_, rhs) = arg.split_once(':')?;
    let trimmed = rhs.trim();
    if let (Some(start), Some(end)) = (trimmed.find('<'), trimmed.find('>')) {
        if end >= start + 1 {
            return Some(trimmed[start + 1..end].trim().to_string());
        }
    }
    if !trimmed.is_empty() {
        Some(trimmed.to_string())
    } else {
        None
    }
}

// Lưu nội dung email nhận được thành file .eml trong thư mục ./mail_inbox
async fn save_eml(env: &MailEnvelope, body: &str) -> Result<PathBuf, Box<dyn Error + Send + Sync>> {
    fs::create_dir_all(MAIL_DIR).await?;
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let id = NEXT_MAIL_ID.fetch_add(1, Ordering::Relaxed);
    let path = PathBuf::from(MAIL_DIR).join(format!("mail_{ts}_{id:04}.eml"));

    // Ghi thêm 2 header phong bì ở đầu file để dễ kiểm tra khi mở bằng trình đọc mail/editor
    let content = format!(
        "X-Envelope-From: <{}>\r\nX-Envelope-To: {}\r\nX-Helo-Domain: {}\r\n\r\n{}",
        env.from,
        env.recipients.join(", "),
        env.helo_domain,
        body
    );
    fs::write(&path, content).await?;
    Ok(path)
}

// =========================================================================
// 1. MINI SMTP SERVER (Xử lý từng phiên kết nối theo State Machine)
// =========================================================================
async fn handle_smtp_client(stream: TcpStream) -> Result<(), Box<dyn Error + Send + Sync>> {
    let peer = stream.peer_addr()?;
    println!("[SMTP SERVER] Ket noi moi tu {peer}");

    let (read_half, mut write_half) = stream.into_split();
    let mut reader = BufReader::new(read_half);

    // Bước bắt buộc của RFC 5321: Server gửi mã 220 chào ngay khi Client vừa kết nối
    write_half
        .write_all(b"220 mini-smtp.local ESMTP Rust Mini SMTP Server\r\n")
        .await?;

    let mut state = SmtpState::Connected;
    let mut envelope = MailEnvelope::new();
    let mut line = String::new();

    loop {
        line.clear();
        let n = reader.read_line(&mut line).await?;
        if n == 0 {
            break; // Client ngắt kết nối đột ngột
        }

        let trimmed = line.trim_end_matches(&['\r', '\n'][..]);
        if trimmed.is_empty() {
            continue;
        }

        // Tách từ khóa lệnh (không phân biệt hoa/thường) và phần tham số
        let (cmd_raw, rest) = match trimmed.split_once(' ') {
            Some((c, r)) => (c, r.trim()),
            None => (trimmed, ""),
        };
        let cmd = cmd_raw.to_ascii_uppercase();
        println!("[SMTP <- {peer}] {trimmed}");

        match cmd.as_str() {
            "EHLO" => {
                if rest.is_empty() {
                    write_half
                        .write_all(b"501 Syntax: EHLO <domain>\r\n")
                        .await?;
                    continue;
                }
                envelope.helo_domain = rest.to_string();
                envelope.reset();
                state = SmtpState::Greeted;
                // Phản hồi đa dòng chuẩn ESMTP: dòng giữa dùng dấu '-', dòng cuối dùng dấu cách
                let resp = format!(
                    "250-mini-smtp.local Hello {rest}\r\n\
                     250-SIZE 10485760\r\n\
                     250 8BITMIME\r\n"
                );
                write_half.write_all(resp.as_bytes()).await?;
            }

            "HELO" => {
                envelope.helo_domain = if rest.is_empty() {
                    peer.ip().to_string()
                } else {
                    rest.to_string()
                };
                envelope.reset();
                state = SmtpState::Greeted;
                let resp = format!("250 mini-smtp.local Hello {}\r\n", envelope.helo_domain);
                write_half.write_all(resp.as_bytes()).await?;
            }

            "MAIL" => {
                if state != SmtpState::Greeted {
                    write_half
                        .write_all(b"503 Bad sequence of commands (can EHLO/HELO truoc)\r\n")
                        .await?;
                    continue;
                }
                if !rest.to_ascii_uppercase().starts_with("FROM:") {
                    write_half
                        .write_all(b"501 Syntax: MAIL FROM:<address>\r\n")
                        .await?;
                    continue;
                }
                match extract_address(rest) {
                    Some(addr) => {
                        envelope.reset();
                        envelope.from = addr;
                        state = SmtpState::MailFrom;
                        write_half.write_all(b"250 2.1.0 OK\r\n").await?;
                    }
                    None => {
                        write_half
                            .write_all(b"501 Dia chi MAIL FROM khong hop le\r\n")
                            .await?;
                    }
                }
            }

            "RCPT" => {
                if state != SmtpState::MailFrom && state != SmtpState::RcptTo {
                    write_half
                        .write_all(b"503 Bad sequence of commands (can MAIL FROM truoc)\r\n")
                        .await?;
                    continue;
                }
                if !rest.to_ascii_uppercase().starts_with("TO:") {
                    write_half
                        .write_all(b"501 Syntax: RCPT TO:<address>\r\n")
                        .await?;
                    continue;
                }
                match extract_address(rest) {
                    Some(addr) => {
                        envelope.recipients.push(addr);
                        state = SmtpState::RcptTo;
                        write_half.write_all(b"250 2.1.5 OK\r\n").await?;
                    }
                    None => {
                        write_half
                            .write_all(b"501 Dia chi RCPT TO khong hop le\r\n")
                            .await?;
                    }
                }
            }

            "DATA" => {
                if state != SmtpState::RcptTo {
                    write_half
                        .write_all(b"503 Bad sequence of commands (can RCPT TO truoc)\r\n")
                        .await?;
                    continue;
                }
                // Báo Client bắt đầu đổ nội dung thư, kết thúc bằng 1 dòng duy nhất chứa dấu '.'
                write_half
                    .write_all(b"354 End data with <CR><LF>.<CR><LF>\r\n")
                    .await?;

                let mut body = String::new();
                let mut data_line = String::new();
                loop {
                    data_line.clear();
                    let read_n = reader.read_line(&mut data_line).await?;
                    if read_n == 0 {
                        return Ok(());
                    }
                    let clean = data_line.trim_end_matches(&['\r', '\n'][..]);
                    if clean == "." {
                        break; // Kết thúc phần DATA
                    }
                    // RFC 5321 Dot-Unstuffing: nếu dòng bắt đầu bằng ".." thì bỏ 1 dấu '.'
                    if let Some(unstuffed) = clean.strip_prefix("..") {
                        body.push('.');
                        body.push_str(unstuffed);
                    } else {
                        body.push_str(clean);
                    }
                    body.push_str("\r\n");
                }

                let saved_path = save_eml(&envelope, &body).await?;
                println!(
                    "[MAIL SAVED] {} | from='{}' -> to={:?} ({} B)",
                    saved_path.display(),
                    envelope.from,
                    envelope.recipients,
                    body.len()
                );

                // Reset phong bì về trạng thái Greeted để nhận tiếp thư khác trên cùng kết nối
                envelope.reset();
                state = SmtpState::Greeted;
                write_half
                    .write_all(b"250 2.0.0 OK: queued as local .eml\r\n")
                    .await?;
            }

            "RSET" => {
                envelope.reset();
                if state != SmtpState::Connected {
                    state = SmtpState::Greeted;
                }
                write_half.write_all(b"250 2.0.0 Reset OK\r\n").await?;
            }

            "NOOP" => {
                write_half.write_all(b"250 2.0.0 OK\r\n").await?;
            }

            "QUIT" => {
                write_half
                    .write_all(b"221 2.0.0 Bye\r\n")
                    .await?;
                break;
            }

            _ => {
                write_half
                    .write_all(b"500 5.5.2 Command not recognized\r\n")
                    .await?;
            }
        }
    }

    println!("[SMTP CLOSED] Ngat ket noi voi {peer}");
    Ok(())
}

async fn run_server(addr: SocketAddr) -> Result<(), Box<dyn Error>> {
    let listener = TcpListener::bind(addr).await?;
    println!("[MINI-SMTP SERVER] Dang lang nghe tai {addr} (Luu .eml tai ./{MAIL_DIR})\n");

    loop {
        let (stream, _) = listener.accept().await?;
        tokio::spawn(async move {
            if let Err(e) = handle_smtp_client(stream).await {
                eprintln!("[SMTP ERR] {e}");
            }
        });
    }
}

// =========================================================================
// 2. CLI TEST TÍCH HỢP (Gửi 1 bức thư mẫu qua đúng giao thức SMTP)
// =========================================================================
async fn read_smtp_reply(
    reader: &mut BufReader<tokio::net::tcp::ReadHalf<'_>>,
) -> Result<(), Box<dyn Error>> {
    loop {
        let mut line = String::new();
        let n = reader.read_line(&mut line).await?;
        if n == 0 {
            break;
        }
        print!("<<< {line}");
        // Phản hồi đa dòng có dấu '-' ở vị trí thứ 3 (vd: "250-..."), dòng cuối là dấu cách
        if line.len() >= 4 && line.as_bytes()[3] != b'-' {
            break;
        }
    }
    Ok(())
}

async fn run_test_client(addr: SocketAddr) -> Result<(), Box<dyn Error>> {
    let mut stream = TcpStream::connect(addr).await?;
    let (read_half, mut write_half) = stream.split();
    let mut reader = BufReader::new(read_half);

    // Đọc banner 220 ban đầu
    read_smtp_reply(&mut reader).await?;

    let commands = [
        "EHLO client.local\r\n",
        "MAIL FROM:<phong@lab.local>\r\n",
        "RCPT TO:<admin@server.local>\r\n",
        "DATA\r\n",
    ];

    for cmd in commands {
        print!(">>> {cmd}");
        write_half.write_all(cmd.as_bytes()).await?;
        read_smtp_reply(&mut reader).await?;
    }

    // Gửi nội dung thư kèm 1 dòng bắt đầu bằng ".." để test Dot-Unstuffing
    let email_body = "\
From: Phong <phong@lab.local>\r\n\
To: Admin <admin@server.local>\r\n\
Subject: Test Rust Mini SMTP Server\r\n\
\r\n\
Xin chao! Day la email gui qua giao thuc SMTP RFC 5321.\r\n\
..Dong nay bat dau bang 1 dau cham sau khi unstuff.\r\n\
.\r\n";

    write_half.write_all(email_body.as_bytes()).await?;
    read_smtp_reply(&mut reader).await?;

    write_half.write_all(b"QUIT\r\n").await?;
    read_smtp_reply(&mut reader).await?;
    Ok(())
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = env::args().skip(1).collect();
    let mode = args.first().map(String::as_str).unwrap_or("server");
    let addr: SocketAddr = args
        .get(1)
        .map(String::as_str)
        .unwrap_or("127.0.0.1:2525")
        .parse()?;

    match mode {
        "server" => run_server(addr).await?,
        "client" => run_test_client(addr).await?,
        _ => {
            println!("Cach dung:");
            println!("  1) SMTP Server : cargo run -- server [127.0.0.1:2525]");
            println!("  2) Test Client : cargo run -- client [127.0.0.1:2525]");
        }
    }
    Ok(())
}


// 4. Chạy và kiểm tra trên 2 cửa sổ PowerShell
// Terminal 1 (Khởi động Mini SMTP Server trên cổng 2525):
// cargo run -- server
// Terminal 2 (Gửi email mẫu và kiểm tra file .eml sinh ra):
// cargo run -- client
// Get-Content .\mail_inbox\*.eml

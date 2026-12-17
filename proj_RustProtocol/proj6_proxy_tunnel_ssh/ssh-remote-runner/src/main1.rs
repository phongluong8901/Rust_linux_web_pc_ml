use async_trait::async_trait; // Hỗ trợ triển khai các phương thức async trong trait Handler của russh
use russh::server::{Auth, Msg, Server as _, Session}; // Các kiểu dữ liệu lõi phía SSH Server
use russh::{client, server, Channel, ChannelId, ChannelMsg, CryptoVec}; // Kênh SSH và bộ đệm mật mã
use russh_keys::key::{KeyPair, PublicKey}; // Cặp khóa máy chủ Ed25519 và khóa công khai
use std::env; // Đọc tham số dòng lệnh (server / exec)
use std::error::Error; // Kiểu lỗi tổng quát Box<dyn Error>
use std::net::SocketAddr; // Địa chỉ IP:Port lắng nghe SSH
use std::sync::Arc; // Chia sẻ cấu hình SSH bất biến
use tokio::process::Command; // Chạy lệnh hệ điều hành bất đồng bộ phía Server

const DEFAULT_USER: &str = "admin";
const DEFAULT_PASS: &str = "rust-ssh-2026";

// =========================================================================
// 1. SSH SERVER (Chạy trên máy đích, nhận kết nối SSH và thực thi lệnh)
// =========================================================================
#[derive(Clone)]
struct SshServer {
    expected_user: String,
    expected_pass: String,
}

// Trait factory: tạo 1 Handler mới cho mỗi kết nối Client TCP đi tới
impl server::Server for SshServer {
    type Handler = SshSessionHandler;

    fn new_client(&mut self, peer_addr: Option<SocketAddr>) -> Self::Handler {
        println!("[SSH SERVER] Ket noi moi tu: {peer_addr:?}");
        SshSessionHandler {
            expected_user: self.expected_user.clone(),
            expected_pass: self.expected_pass.clone(),
            authed_user: None,
        }
    }
}

struct SshSessionHandler {
    expected_user: String,
    expected_pass: String,
    authed_user: Option<String>,
}

#[async_trait]
impl server::Handler for SshSessionHandler {
    type Error = russh::Error;

    // Xác thực bằng Username / Password
    async fn auth_password(&mut self, user: &str, password: &str) -> Result<Auth, Self::Error> {
        if user == self.expected_user && password == self.expected_pass {
            self.authed_user = Some(user.to_string());
            println!("[SSH SERVER] User '{user}' dang nhap THANH CONG!");
            Ok(Auth::Accept)
        } else {
            eprintln!("[SSH SERVER] Tu choi user '{user}': Sai mat khau!");
            Ok(Auth::Reject {
                proceed_with_methods: None,
            })
        }
    }

    // Chấp nhận mở kênh phiên làm việc (session channel) sau khi đăng nhập
    async fn channel_open_session(
        &mut self,
        _channel: Channel<Msg>,
        _session: &mut Session,
    ) -> Result<bool, Self::Error> {
        Ok(true)
    }

    // Xử lý yêu cầu thực thi lệnh từ xa: `ssh user@host "<command>"`
    async fn exec_request(
        &mut self,
        channel: ChannelId,
        data: &[u8],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        let cmd_str = String::from_utf8_lossy(data).to_string();
        let user = self.authed_user.as_deref().unwrap_or("unknown");
        println!("[SSH EXEC | {user}] Dang chay lenh: '{cmd_str}'");

        // Báo cho Client biết Server đã chấp nhận yêu cầu exec
        session.channel_success(channel);

        // Chạy lệnh thông qua shell của hệ điều hành (cmd /C trên Windows, sh -c trên Linux/macOS)
        #[cfg(windows)]
        let output = Command::new("cmd").args(["/C", &cmd_str]).output().await;
        #[cfg(unix)]
        let output = Command::new("sh").args(["-c", &cmd_str]).output().await;

        match output {
            Ok(out) => {
                // Đẩy toàn bộ stdout về Client qua kênh dữ liệu chuẩn
                if !out.stdout.is_empty() {
                    session.data(channel, CryptoVec::from_slice(&out.stdout));
                }
                // Đẩy stderr về Client qua extended_data (mã 1 = SSH_EXTENDED_DATA_STDERR)
                if !out.stderr.is_empty() {
                    session.extended_data(channel, 1, CryptoVec::from_slice(&out.stderr));
                }
                let exit_code = out.status.code().unwrap_or(1) as u32;
                session.exit_status_request(channel, exit_code);
            }
            Err(e) => {
                let err_msg = format!("Loi thuc thi lenh: {e}\n");
                session.extended_data(channel, 1, CryptoVec::from_slice(err_msg.as_bytes()));
                session.exit_status_request(channel, 1);
            }
        }

        // Kết thúc luồng và đóng kênh SSH gọn gàng
        session.eof(channel);
        session.close(channel);
        Ok(())
    }
}

async fn run_server(addr: SocketAddr, user: String, pass: String) -> Result<(), Box<dyn Error>> {
    // Tự động sinh khóa máy chủ (Host Key) chuẩn Ed25519 cho phiên chạy này
    let host_key = KeyPair::generate_ed25519().ok_or("Khong the sinh khoa Ed25519")?;
    let config = Arc::new(server::Config {
        inactivity_timeout: Some(std::time::Duration::from_secs(300)),
        auth_rejection_time: std::time::Duration::from_secs(1),
        keys: vec![host_key],
        ..Default::default()
    });

    let mut srv = SshServer {
        expected_user: user.clone(),
        expected_pass: pass,
    };

    println!("[SSH SERVER] Dang lang nghe SSH tai {addr} (user='{user}')");
    srv.run_on_address(config, addr).await?;
    Ok(())
}

// =========================================================================
// 2. SSH CLIENT (Kết nối tới SSH Server, chạy lệnh và in kết quả)
// =========================================================================
struct SshClientHandler;

#[async_trait]
impl client::Handler for SshClientHandler {
    type Error = russh::Error;

    // Bỏ qua kiểm tra known_hosts trong môi trường lab (production nên đối chiếu fingerprint)
    async fn check_server_key(
        &mut self,
        _server_public_key: &PublicKey,
    ) -> Result<bool, Self::Error> {
        Ok(true)
    }
}

async fn run_client_exec(
    addr: SocketAddr,
    user: &str,
    pass: &str,
    command: &str,
) -> Result<(), Box<dyn Error>> {
    let config = Arc::new(client::Config::default());
    println!("[SSH CLIENT] Dang ket noi toi {user}@{addr}...");

    let mut session = client::connect(config, addr, SshClientHandler).await?;
    let authed = session.authenticate_password(user, pass).await?;
    if !authed {
        return Err("Xac thuc SSH that bai (sai user/password)".into());
    }

    // Mở kênh session và gửi lệnh exec
    let mut channel = session.channel_open_session().await?;
    channel.exec(true, command).await?;

    let mut exit_code: Option<u32> = None;
    while let Some(msg) = channel.wait().await {
        match msg {
            ChannelMsg::Data { ref data } => {
                print!("{}", String::from_utf8_lossy(data));
            }
            ChannelMsg::ExtendedData { ref data, .. } => {
                eprint!("{}", String::from_utf8_lossy(data));
            }
            ChannelMsg::ExitStatus { exit_status } => {
                exit_code = Some(exit_status);
            }
            ChannelMsg::Eof | ChannelMsg::Close => break,
            _ => {}
        }
    }

    println!("\n[SSH CLIENT] Lenh ket thuc voi exit_code={exit_code:?}");
    session
        .disconnect(russh::Disconnect::ByApplication, "", "en")
        .await?;
    Ok(())
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = env::args().skip(1).collect();
    let mode = args.first().map(String::as_str).unwrap_or("help");

    match mode {
        "server" => {
            let addr: SocketAddr = args
                .get(1)
                .map(String::as_str)
                .unwrap_or("127.0.0.1:2222")
                .parse()?;
            run_server(addr, DEFAULT_USER.to_string(), DEFAULT_PASS.to_string()).await?;
        }
        "exec" => {
            let addr: SocketAddr = args
                .get(1)
                .map(String::as_str)
                .unwrap_or("127.0.0.1:2222")
                .parse()?;
            let cmd = args
                .get(2)
                .map(String::as_str)
                .unwrap_or("echo Xin chao tu Rust SSH Server! && hostname");
            run_client_exec(addr, DEFAULT_USER, DEFAULT_PASS, cmd).await?;
        }
        _ => {
            println!("Cach dung:");
            println!("  1) SSH Server : cargo run -- server [127.0.0.1:2222]");
            println!("  2) SSH Client : cargo run -- exec [127.0.0.1:2222] \"<lenh>\"");
        }
    }

    Ok(())
}

// 4. Chạy và kiểm tra trên 2 cửa sổ PowerShell
// Terminal 1 (Chạy SSH Server thuần Rust trên cổng 2222):
// cargo run -- server
// Terminal 2 (Chạy SSH Client thuần Rust gửi lệnh từ xa):
// cargo run -- exec 127.0.0.1:2222 "whoami && ver"

// # Hoặc test trực tiếp bằng chính lệnh ssh của Windows (mật khẩu: rust-ssh-2026):
// # ssh -p 2222 admin@127.0.0.1 "hostname"

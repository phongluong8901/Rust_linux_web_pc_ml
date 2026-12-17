// Sang Bước 2 của ssh-remote-runner: nâng cấp xác thực Public Key (Ed25519) không cần mật khẩu — bổ sung lệnh keygen tự sinh cặp khóa client_ed25519.pem & client_ed25519.pub, phía Server nạp khóa công khai để xác minh chữ ký trong auth_publickey, còn Client dùng authenticate_publickey (vẫn giữ Password làm phương án dự phòng nếu chưa tạo khóa).

use async_trait::async_trait;
use russh::server::{Auth, Msg, Server as _, Session};
use russh::{client, server, Channel, ChannelId, ChannelMsg, CryptoVec};
use russh_keys::key::{KeyPair, PublicKey};
use russh_keys::PublicKeyBase64; // [M] Trait xuất/đọc khóa công khai dạng Base64 chuẩn SSH
use std::env;
use std::error::Error;
use std::fs; // [M] Đọc/ghi file khóa Ed25519 trên đĩa
use std::net::SocketAddr;
use std::path::Path; // [M] Kiểm tra sự tồn tại của file khóa
use std::sync::Arc;
use tokio::process::Command;

const DEFAULT_USER: &str = "admin";
const DEFAULT_PASS: &str = "rust-ssh-2026";
const PRIVATE_KEY_FILE: &str = "client_ed25519.pem"; // [M] File khóa bí mật (Client giữ)
const PUBLIC_KEY_FILE: &str = "client_ed25519.pub";  // [M] File khóa công khai (Server nạp vào authorized_keys)

// [M] Sinh cặp khóa Ed25519 mới và lưu ra 2 file .pem (private) & .pub (public base64)
fn generate_client_keypair() -> Result<(), Box<dyn Error>> { // [M]
    let key = KeyPair::generate_ed25519().ok_or("Khong the sinh khoa Ed25519")?;
    let pub_key = key.clone_public_key()?;

    // Lưu private key theo chuẩn PKCS#8 PEM
    let mut pem_buf = Vec::new();
    russh_keys::encode_pkcs8_pem(&key, &mut pem_buf)?;
    fs::write(PRIVATE_KEY_FILE, pem_buf)?;

    // Lưu public key dạng Base64 (tương tự nội dung trong ~/.ssh/authorized_keys)
    fs::write(PUBLIC_KEY_FILE, pub_key.public_key_base64())?;

    println!("[KEYGEN] Da sinh cap khoa Ed25519 thanh cong:");
    println!("  - Private key (Client) : {PRIVATE_KEY_FILE}");
    println!("  - Public key  (Server) : {PUBLIC_KEY_FILE}");
    Ok(())
}

// =========================================================================
// 1. SSH SERVER (Hỗ trợ cả Public Key Ed25519 & Password)
// =========================================================================
#[derive(Clone)]
struct SshServer {
    expected_user: String,
    expected_pass: String,
    authorized_key: Option<PublicKey>, // [M] Khóa công khai được phép đăng nhập không cần mật khẩu
}

impl server::Server for SshServer {
    type Handler = SshSessionHandler;

    fn new_client(&mut self, peer_addr: Option<SocketAddr>) -> Self::Handler {
        println!("[SSH SERVER] Ket noi moi tu: {peer_addr:?}");
        SshSessionHandler {
            expected_user: self.expected_user.clone(),
            expected_pass: self.expected_pass.clone(),
            authorized_key: self.authorized_key.clone(), // [M]
            authed_user: None,
        }
    }
}

struct SshSessionHandler {
    expected_user: String,
    expected_pass: String,
    authorized_key: Option<PublicKey>, // [M]
    authed_user: Option<String>,
}

#[async_trait]
impl server::Handler for SshSessionHandler {
    type Error = russh::Error;

    // [M] Xác thực bằng Public Key (russh tự động xác minh chữ ký mật mã trước khi gọi hàm này)
    async fn auth_publickey(
        &mut self,
        user: &str,
        public_key: &PublicKey,
    ) -> Result<Auth, Self::Error> {
        if user == self.expected_user {
            if let Some(ref allowed) = self.authorized_key {
                if public_key == allowed {
                    self.authed_user = Some(user.to_string());
                    println!("[SSH SERVER] User '{user}' dang nhap bang PUBLIC KEY (Ed25519) THANH CONG!");
                    return Ok(Auth::Accept);
                }
            }
        }
        eprintln!("[SSH SERVER] Tu choi Public Key cua user '{user}'!");
        Ok(Auth::Reject {
            proceed_with_methods: None,
        })
    }

    async fn auth_password(&mut self, user: &str, password: &str) -> Result<Auth, Self::Error> {
        if user == self.expected_user && password == self.expected_pass {
            self.authed_user = Some(user.to_string());
            println!("[SSH SERVER] User '{user}' dang nhap bang PASSWORD THANH CONG!");
            Ok(Auth::Accept)
        } else {
            eprintln!("[SSH SERVER] Tu choi user '{user}': Sai mat khau!");
            Ok(Auth::Reject {
                proceed_with_methods: None,
            })
        }
    }

    async fn channel_open_session(
        &mut self,
        _channel: Channel<Msg>,
        _session: &mut Session,
    ) -> Result<bool, Self::Error> {
        Ok(true)
    }

    async fn exec_request(
        &mut self,
        channel: ChannelId,
        data: &[u8],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        let cmd_str = String::from_utf8_lossy(data).to_string();
        let user = self.authed_user.as_deref().unwrap_or("unknown");
        println!("[SSH EXEC | {user}] Dang chay lenh: '{cmd_str}'");

        session.channel_success(channel);

        #[cfg(windows)]
        let output = Command::new("cmd").args(["/C", &cmd_str]).output().await;
        #[cfg(unix)]
        let output = Command::new("sh").args(["-c", &cmd_str]).output().await;

        match output {
            Ok(out) => {
                if !out.stdout.is_empty() {
                    session.data(channel, CryptoVec::from_slice(&out.stdout));
                }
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

        session.eof(channel);
        session.close(channel);
        Ok(())
    }
}

async fn run_server(addr: SocketAddr, user: String, pass: String) -> Result<(), Box<dyn Error>> {
    let host_key = KeyPair::generate_ed25519().ok_or("Khong the sinh khoa Ed25519")?;

    // [M] Tự động nạp file public key nếu đã chạy `keygen`
    let authorized_key = if Path::new(PUBLIC_KEY_FILE).exists() {
        let b64 = fs::read_to_string(PUBLIC_KEY_FILE)?;
        let pk = russh_keys::parse_public_key_base64(b64.trim())?;
        println!("[SSH SERVER] Da nap Authorized Public Key tu '{PUBLIC_KEY_FILE}'");
        Some(pk)
    } else {
        println!("[SSH SERVER] Chua co '{PUBLIC_KEY_FILE}' -> chi bat xac thuc Password.");
        None
    };

    let config = Arc::new(server::Config {
        inactivity_timeout: Some(std::time::Duration::from_secs(300)),
        auth_rejection_time: std::time::Duration::from_secs(1),
        keys: vec![host_key],
        ..Default::default()
    });

    let mut srv = SshServer {
        expected_user: user.clone(),
        expected_pass: pass,
        authorized_key, // [M]
    };

    println!("[SSH SERVER] Dang lang nghe SSH tai {addr} (user='{user}')");
    srv.run_on_address(config, addr).await?;
    Ok(())
}

// =========================================================================
// 2. SSH CLIENT (Ưu tiên Public Key Ed25519, fallback sang Password)
// =========================================================================
struct SshClientHandler;

#[async_trait]
impl client::Handler for SshClientHandler {
    type Error = russh::Error;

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

    // [M] Ưu tiên xác thực bằng Private Key Ed25519 nếu có sẵn file client_ed25519.pem
    let authed = if Path::new(PRIVATE_KEY_FILE).exists() {
        println!("[SSH CLIENT] Su dung Private Key '{PRIVATE_KEY_FILE}' de xac thuc...");
        let key_pair = russh_keys::load_secret_key(PRIVATE_KEY_FILE, None)?;
        session
            .authenticate_publickey(user, Arc::new(key_pair))
            .await?
    } else {
        println!("[SSH CLIENT] Khong thay file khoa -> xac thuc bang Password...");
        session.authenticate_password(user, pass).await?
    };

    if !authed {
        return Err("Xac thuc SSH that bai (sai khoa hoac sai mat khau)".into());
    }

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
        "keygen" => { // [M] Lệnh sinh cặp khóa Ed25519
            generate_client_keypair()?;
        }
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
            println!("  1) Sinh khoa Ed25519 : cargo run -- keygen"); // [M]
            println!("  2) SSH Server        : cargo run -- server [127.0.0.1:2222]");
            println!("  3) SSH Client        : cargo run -- exec [127.0.0.1:2222] \"<lenh>\"");
        }
    }

    Ok(())
}

// 2. Chạy và kiểm tra xác thực Public Key
// Bước A — Sinh cặp khóa Ed25519:
// cargo run -- keygen
// Terminal 1 (Chạy SSH Server — tự nạp client_ed25519.pub):
// cargo run -- server
// Terminal 2 (Chạy SSH Client — tự dùng client_ed25519.pem không cần mật khẩu):
// cargo run -- exec 127.0.0.1:2222 "whoami && hostname"
// (Terminal 1 sẽ in [SSH SERVER] User 'admin' dang nhap bang PUBLIC KEY (Ed25519) THANH CONG!.)

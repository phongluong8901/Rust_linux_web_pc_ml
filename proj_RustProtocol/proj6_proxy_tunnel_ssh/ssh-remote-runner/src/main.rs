// Sang Bước 3 (bước cuối của ssh-remote-runner & Nhóm 6): mở rộng thành Multi-Host Runner (multi) — kết nối và thực thi đồng thời 1 lệnh trên nhiều SSH Server cùng lúc bằng tokio::spawn, đo thời gian phản hồi và gom kết quả (stdout, stderr, exit_code) theo từng host.

use async_trait::async_trait;
use russh::server::{Auth, Msg, Server as _, Session};
use russh::{client, server, Channel, ChannelId, ChannelMsg, CryptoVec};
use russh_keys::key::{KeyPair, PublicKey};
use russh_keys::PublicKeyBase64;
use std::env;
use std::error::Error;
use std::fs;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant}; // [M] Đo thời gian thực thi và đặt timeout kết nối cho từng host
use tokio::process::Command;

const DEFAULT_USER: &str = "admin";
const DEFAULT_PASS: &str = "rust-ssh-2026";
const PRIVATE_KEY_FILE: &str = "client_ed25519.pem";
const PUBLIC_KEY_FILE: &str = "client_ed25519.pub";

fn generate_client_keypair() -> Result<(), Box<dyn Error>> {
    let key = KeyPair::generate_ed25519().ok_or("Khong the sinh khoa Ed25519")?;
    let pub_key = key.clone_public_key()?;

    let mut pem_buf = Vec::new();
    russh_keys::encode_pkcs8_pem(&key, &mut pem_buf)?;
    fs::write(PRIVATE_KEY_FILE, pem_buf)?;
    fs::write(PUBLIC_KEY_FILE, pub_key.public_key_base64())?;

    println!("[KEYGEN] Da sinh cap khoa Ed25519 thanh cong:");
    println!("  - Private key (Client) : {PRIVATE_KEY_FILE}");
    println!("  - Public key  (Server) : {PUBLIC_KEY_FILE}");
    Ok(())
}

// =========================================================================
// 1. SSH SERVER (Public Key Ed25519 + Password)
// =========================================================================
#[derive(Clone)]
struct SshServer {
    expected_user: String,
    expected_pass: String,
    authorized_key: Option<PublicKey>,
}

impl server::Server for SshServer {
    type Handler = SshSessionHandler;

    fn new_client(&mut self, peer_addr: Option<SocketAddr>) -> Self::Handler {
        println!("[SSH SERVER] Ket noi moi tu: {peer_addr:?}");
        SshSessionHandler {
            expected_user: self.expected_user.clone(),
            expected_pass: self.expected_pass.clone(),
            authorized_key: self.authorized_key.clone(),
            authed_user: None,
        }
    }
}

struct SshSessionHandler {
    expected_user: String,
    expected_pass: String,
    authorized_key: Option<PublicKey>,
    authed_user: Option<String>,
}

#[async_trait]
impl server::Handler for SshSessionHandler {
    type Error = russh::Error;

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
        inactivity_timeout: Some(Duration::from_secs(300)),
        auth_rejection_time: Duration::from_secs(1),
        keys: vec![host_key],
        ..Default::default()
    });

    let mut srv = SshServer {
        expected_user: user.clone(),
        expected_pass: pass,
        authorized_key,
    };

    println!("[SSH SERVER] Dang lang nghe SSH tai {addr} (user='{user}')");
    srv.run_on_address(config, addr).await?;
    Ok(())
}

// =========================================================================
// 2. SSH CLIENT & MULTI-HOST RUNNER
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

// [M] Kết quả gom được từ 1 host sau khi thực thi lệnh SSH
struct ExecResult { // [M]
    host: SocketAddr, // [M]
    stdout: String, // [M]
    stderr: String, // [M]
    exit_code: Option<u32>, // [M]
    elapsed_ms: u128, // [M]
} // [M]

// [M] Tách logic thực thi trên 1 host thành hàm trả về ExecResult để tái sử dụng cho cả `exec` và `multi`
async fn exec_on_host( // [M]
    addr: SocketAddr,
    user: &str,
    pass: &str,
    command: &str,
    private_key: Option<Arc<KeyPair>>,
) -> Result<ExecResult, Box<dyn Error + Send + Sync>> {
    let start = Instant::now();
    let config = Arc::new(client::Config::default());

    // [M] Đặt timeout 5 giây cho bước kết nối TCP + bắt tay SSH để 1 host chết không làm treo cả cụm
    let mut session = tokio::time::timeout(
        Duration::from_secs(5),
        client::connect(config, addr, SshClientHandler),
    )
    .await
    .map_err(|_| format!("Timeout khi ket noi toi {addr}"))??;

    let authed = if let Some(key_pair) = private_key {
        session.authenticate_publickey(user, key_pair).await?
    } else {
        session.authenticate_password(user, pass).await?
    };

    if !authed {
        return Err(format!("Xac thuc SSH that bai tai {addr}").into());
    }

    let mut channel = session.channel_open_session().await?;
    channel.exec(true, command).await?;

    let mut stdout = String::new();
    let mut stderr = String::new();
    let mut exit_code: Option<u32> = None;

    while let Some(msg) = channel.wait().await {
        match msg {
            ChannelMsg::Data { ref data } => {
                stdout.push_str(&String::from_utf8_lossy(data));
            }
            ChannelMsg::ExtendedData { ref data, .. } => {
                stderr.push_str(&String::from_utf8_lossy(data));
            }
            ChannelMsg::ExitStatus { exit_status } => {
                exit_code = Some(exit_status);
            }
            ChannelMsg::Eof | ChannelMsg::Close => break,
            _ => {}
        }
    }

    let _ = session
        .disconnect(russh::Disconnect::ByApplication, "", "en")
        .await;

    Ok(ExecResult {
        host: addr,
        stdout,
        stderr,
        exit_code,
        elapsed_ms: start.elapsed().as_millis(),
    })
}

// [M] Đọc sẵn Private Key 1 lần để chia sẻ Arc<KeyPair> cho toàn bộ các task Multi-Host
fn load_shared_private_key() -> Option<Arc<KeyPair>> { // [M]
    if Path::new(PRIVATE_KEY_FILE).exists() {
        russh_keys::load_secret_key(PRIVATE_KEY_FILE, None)
            .ok()
            .map(Arc::new)
    } else {
        None
    }
}

// [M] Chạy song song 1 lệnh trên danh sách nhiều SSH Server và tổng hợp báo cáo
async fn run_multi_exec( // [M]
    hosts: Vec<SocketAddr>,
    user: String,
    pass: String,
    command: String,
) {
    let total_start = Instant::now();
    let shared_key = load_shared_private_key();
    let auth_label = if shared_key.is_some() { "Public Key (Ed25519)" } else { "Password" };

    println!(
        "[MULTI-RUNNER] Chay song song lenh '{command}' tren {} host (Auth: {auth_label})...\n",
        hosts.len()
    );

    // Khởi chạy đồng thời tất cả các kết nối SSH bằng tokio::spawn
    let mut handles = Vec::with_capacity(hosts.len());
    for host in hosts {
        let u = user.clone();
        let p = pass.clone();
        let c = command.clone();
        let k = shared_key.clone();
        handles.push((
            host,
            tokio::spawn(async move { exec_on_host(host, &u, &p, &c, k).await }),
        ));
    }

    // Gom và in kết quả gọn gàng theo từng host
    let mut ok_count = 0_usize;
    let total = handles.len();
    for (host, handle) in handles {
        println!("==================== [HOST: {host}] ====================");
        match handle.await {
            Ok(Ok(res)) => {
                ok_count += 1;
                println!("Trang thai : OK | exit_code={:?} | thoi gian={} ms", res.exit_code, res.elapsed_ms);
                if !res.stdout.trim().is_empty() {
                    println!("--- stdout ---\n{}", res.stdout.trim_end());
                }
                if !res.stderr.trim().is_empty() {
                    println!("--- stderr ---\n{}", res.stderr.trim_end());
                }
            }
            Ok(Err(e)) => eprintln!("Trang thai : LOI -> {e}"),
            Err(e) => eprintln!("Trang thai : TASK PANIC -> {e}"),
        }
        println!();
    }

    println!(
        "[MULTI-RUNNER DONE] Thanh cong {ok_count}/{total} host | Tong thoi gian: {} ms",
        total_start.elapsed().as_millis()
    );
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = env::args().skip(1).collect();
    let mode = args.first().map(String::as_str).unwrap_or("help");

    match mode {
        "keygen" => {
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
            let key = load_shared_private_key();
            match exec_on_host(addr, DEFAULT_USER, DEFAULT_PASS, cmd, key).await {
                Ok(res) => {
                    print!("{}", res.stdout);
                    eprint!("{}", res.stderr);
                    println!(
                        "\n[SSH CLIENT] Host {} ket thuc | exit_code={:?} | {} ms",
                        res.host, res.exit_code, res.elapsed_ms
                    );
                }
                Err(e) => eprintln!("[SSH CLIENT ERR] {e}"),
            }
        }
        "multi" => { // [M] Chạy đồng thời trên nhiều host ngăn cách bằng dấu phẩy
            let hosts_str = args
                .get(1)
                .map(String::as_str)
                .unwrap_or("127.0.0.1:2222,127.0.0.1:2223");
            let cmd = args
                .get(2)
                .map(String::as_str)
                .unwrap_or("hostname && echo OK");
            let hosts: Vec<SocketAddr> = hosts_str
                .split(',')
                .filter_map(|s| s.trim().parse::<SocketAddr>().ok())
                .collect();
            if hosts.is_empty() {
                return Err("Danh sach host khong hop le!".into());
            }
            run_multi_exec(
                hosts,
                DEFAULT_USER.to_string(),
                DEFAULT_PASS.to_string(),
                cmd.to_string(),
            )
            .await;
        }
        _ => {
            println!("Cach dung:");
            println!("  1) Sinh khoa Ed25519 : cargo run -- keygen");
            println!("  2) SSH Server        : cargo run -- server [127.0.0.1:2222]");
            println!("  3) SSH Client (1)    : cargo run -- exec [127.0.0.1:2222] \"<lenh>\"");
            println!("  4) Multi-Host Runner : cargo run -- multi \"127.0.0.1:2222,127.0.0.1:2223\" \"<lenh>\""); // [M]
        }
    }

    Ok(())
}

// 2. Chạy và kiểm tra Multi-Host Runner trên 3 cửa sổ PowerShell
// Terminal 1 (SSH Server #1 trên cổng 2222):
// cargo run -- server 127.0.0.1:2222
// Terminal 2 (SSH Server #2 trên cổng 2223):
// cargo run -- server 127.0.0.1:2223
// Terminal 3 (Chạy đồng thời trên cả 2 server + thử thêm 1 cổng 2224 chưa bật để kiểm chứng cơ chế không bị treo):
// cargo run -- multi "127.0.0.1:2222,127.0.0.1:2223,127.0.0.1:2224" "hostname && whoam
use aes_gcm::{
    aead::{Aead, KeyInit, Payload},
    Aes256Gcm, Nonce,
};
use argon2::Argon2;
use rand::{rngs::OsRng, RngCore};
use rusqlite::{params, Connection};
use sha2::{Digest, Sha256};
use std::env;
use std::error::Error;
use subtle::ConstantTimeEq;
use zeroize::Zeroize;

const DB_PATH: &str = "vault.db";

// Đọc mật khẩu chính từ biến môi trường VAULT_PASS (tiện test) hoặc hỏi ẩn ký tự trên terminal
fn read_master_password(prompt: &str) -> Result<String, Box<dyn Error>> {
    if let Ok(pw) = env::var("VAULT_PASS") {
        if !pw.is_empty() {
            return Ok(pw);
        }
    }
    let pw = rpassword::prompt_password(prompt)?;
    if pw.is_empty() {
        return Err("Mat khau chinh khong duoc de trong".into());
    }
    Ok(pw)
}

// Dẫn xuất khóa đối xứng 32 byte (256-bit) từ Master Password + Salt 16 byte bằng Argon2id
fn derive_master_key(password: &str, salt: &[u8; 16]) -> Result<[u8; 32], Box<dyn Error>> {
    let mut key = [0u8; 32];
    Argon2::default()
        .hash_password_into(password.as_bytes(), salt, &mut key)
        .map_err(|e| format!("Argon2id KDF that bai: {e}"))?;
    Ok(key)
}

// Tạo mã kiểm chứng (verifier = SHA-256("verifier:" || master_key)) để kiểm tra đúng mật khẩu
fn compute_verifier(master_key: &[u8; 32]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(b"cli-pass-manager-verifier-v1:");
    hasher.update(master_key);
    hasher.finalize().into()
}

// Mở kết nối SQLite và xác thực mật khẩu chính theo thời gian hằng (ConstantTimeEq)
fn unlock_vault() -> Result<(Connection, [u8; 32]), Box<dyn Error>> {
    let conn = Connection::open(DB_PATH)?;
    let (salt_vec, stored_verifier): (Vec<u8>, Vec<u8>) = conn
        .query_row(
            "SELECT salt, verifier FROM vault_meta WHERE id = 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(|_| "Chua khoi tao vault! Hay chay 'cargo run -- init' truoc.")?;

    if salt_vec.len() != 16 || stored_verifier.len() != 32 {
        return Err("Du lieu vault_meta bi hong".into());
    }

    let mut salt = [0u8; 16];
    salt.copy_from_slice(&salt_vec);

    let mut pw = read_master_password("Nhap Master Password: ")?;
    let mut master_key = derive_master_key(&pw, &salt)?;
    pw.zeroize(); // Xóa mật khẩu gốc khỏi RAM ngay lập tức

    let computed = compute_verifier(&master_key);
    // So sánh toàn bộ 32 byte theo thời gian hằng để chống timing side-channel
    let is_valid: bool = computed.ct_eq(&stored_verifier).into();
    if !is_valid {
        master_key.zeroize();
        return Err("SAI MASTER PASSWORD! Tu choi mo khoa vault.".into());
    }

    Ok((conn, master_key))
}

// =========================================================================
// 1. INIT: Tạo file vault.db, sinh salt ngẫu nhiên và lưu verifier
// =========================================================================
fn cmd_init() -> Result<(), Box<dyn Error>> {
    let conn = Connection::open(DB_PATH)?;
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS vault_meta (
            id       INTEGER PRIMARY KEY CHECK (id = 1),
            salt     BLOB NOT NULL,
            verifier BLOB NOT NULL
        );
        CREATE TABLE IF NOT EXISTS entries (
            service    TEXT PRIMARY KEY,
            username   TEXT NOT NULL,
            nonce      BLOB NOT NULL,
            ciphertext BLOB NOT NULL
        );",
    )?;

    let exists: i64 = conn.query_row("SELECT COUNT(*) FROM vault_meta", [], |r| r.get(0))?;
    if exists > 0 {
        return Err("Vault da duoc khoi tao truoc do (vault.db).".into());
    }

    let mut pw = read_master_password("Dat Master Password moi: ")?;
    let mut salt = [0u8; 16];
    OsRng.fill_bytes(&mut salt);

    let mut master_key = derive_master_key(&pw, &salt)?;
    pw.zeroize();

    let verifier = compute_verifier(&master_key);
    master_key.zeroize();

    conn.execute(
        "INSERT INTO vault_meta (id, salt, verifier) VALUES (1, ?1, ?2)",
        params![salt.as_slice(), verifier.as_slice()],
    )?;

    println!("[INIT OK] Da tao vault bao mat tai '{DB_PATH}' (Argon2id + AES-256-GCM).");
    Ok(())
}

// =========================================================================
// 2. ADD: Mã hóa mật khẩu dịch vụ bằng AES-256-GCM (AAD = "service:username")
// =========================================================================
fn cmd_add(service: &str, username: &str, secret: &str) -> Result<(), Box<dyn Error>> {
    let (conn, mut master_key) = unlock_vault()?;
    let cipher =
        Aes256Gcm::new_from_slice(&master_key).map_err(|_| "Khoi tao AES-256-GCM that bai")?;
    master_key.zeroize();

    let mut nonce_bytes = [0u8; 12];
    OsRng.fill_bytes(&mut nonce_bytes);

    // Gắn (service, username) làm AAD -> nếu ai đó sửa DB tráo ciphertext sang dòng khác sẽ bị từ chối
    let aad = format!("{service}:{username}");
    let ciphertext = cipher
        .encrypt(
            Nonce::from_slice(&nonce_bytes),
            Payload {
                msg: secret.as_bytes(),
                aad: aad.as_bytes(),
            },
        )
        .map_err(|_| "Ma hoa ban ghi that bai")?;

    conn.execute(
        "INSERT OR REPLACE INTO entries (service, username, nonce, ciphertext)
         VALUES (?1, ?2, ?3, ?4)",
        params![
            service,
            username,
            nonce_bytes.as_slice(),
            ciphertext.as_slice()
        ],
    )?;

    println!("[ADD OK] Da luu & ma hoa tai khoan cho '{service}' (user='{username}').");
    Ok(())
}

// =========================================================================
// 3. GET: Giải mã & xác thực AAD để lấy lại mật khẩu
// =========================================================================
fn cmd_get(service: &str) -> Result<(), Box<dyn Error>> {
    let (conn, mut master_key) = unlock_vault()?;
    let cipher =
        Aes256Gcm::new_from_slice(&master_key).map_err(|_| "Khoi tao AES-256-GCM that bai")?;
    master_key.zeroize();

    let (username, nonce_vec, ciphertext): (String, Vec<u8>, Vec<u8>) = conn
        .query_row(
            "SELECT username, nonce, ciphertext FROM entries WHERE service = ?1",
            params![service],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .map_err(|_| format!("Khong tim thay dich vu '{service}' trong vault."))?;

    let aad = format!("{service}:{username}");
    let mut plain = cipher
        .decrypt(
            Nonce::from_slice(&nonce_vec),
            Payload {
                msg: ciphertext.as_slice(),
                aad: aad.as_bytes(),
            },
        )
        .map_err(|_| "GIAI MA THAT BAI! Ban ghi trong DB da bi chinh sua hoac trao doi.")?;

    let secret_str = String::from_utf8_lossy(&plain).to_string();
    plain.zeroize();

    println!("Service  : {service}");
    println!("Username : {username}");
    println!("Password : {secret_str}");
    Ok(())
}

// =========================================================================
// 4. LIST & DEL: Liệt kê và xóa bản ghi
// =========================================================================
fn cmd_list() -> Result<(), Box<dyn Error>> {
    let (conn, mut master_key) = unlock_vault()?;
    master_key.zeroize();

    let mut stmt = conn.prepare("SELECT service, username FROM entries ORDER BY service")?;
    let rows = stmt.query_map([], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;

    println!("Danh sach tai khoan trong vault:");
    let mut count = 0;
    for row in rows {
        let (svc, user) = row?;
        println!("  - {svc:<20} | user={user}");
        count += 1;
    }
    if count == 0 {
        println!("  (Trong)");
    }
    Ok(())
}

fn cmd_del(service: &str) -> Result<(), Box<dyn Error>> {
    let (conn, mut master_key) = unlock_vault()?;
    master_key.zeroize();

    let affected = conn.execute("DELETE FROM entries WHERE service = ?1", params![service])?;
    if affected > 0 {
        println!("[DEL OK] Da xoa '{service}' khoi vault.");
    } else {
        println!("[DEL] Khong tim thay '{service}'.");
    }
    Ok(())
}

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = env::args().skip(1).collect();
    let cmd = args.first().map(String::as_str).unwrap_or("help");

    match cmd {
        "init" => cmd_init()?,
        "add" => {
            if args.len() < 4 {
                return Err("Cach dung: cargo run -- add <service> <username> <password>".into());
            }
            cmd_add(&args[1], &args[2], &args[3])?;
        }
        "get" => {
            if args.len() < 2 {
                return Err("Cach dung: cargo run -- get <service>".into());
            }
            cmd_get(&args[1])?;
        }
        "list" => cmd_list()?,
        "del" => {
            if args.len() < 2 {
                return Err("Cach dung: cargo run -- del <service>".into());
            }
            cmd_del(&args[1])?;
        }
        _ => {
            println!("cli-pass-manager - Argon2id + AES-256-GCM + SQLite + ConstantTimeEq");
            println!("Cach dung (co the dat $env:VAULT_PASS de test nhanh):");
            println!("  1) Khoi tao : cargo run -- init");
            println!("  2) Them     : cargo run -- add <service> <username> <password>");
            println!("  3) Xem      : cargo run -- get <service>");
            println!("  4) Liet ke  : cargo run -- list");
            println!("  5) Xoa      : cargo run -- del <service>");
        }
    }
    Ok(())
}

// 4. Chạy và kiểm tra
// # Đặt tạm biến môi trường để test nhanh (hoặc bỏ qua để nhập ẩn ký tự trực tiếp)
// $env:VAULT_PASS = "MasterSecret#2026"

// # 1. Khởi tạo vault.db
// cargo run -- init

// # 2. Thêm 2 tài khoản
// cargo run -- add github phongluong8901 "ghp_SuperSecretToken123"
// cargo run -- add orangepi root "OpI#9090Pass"

// # 3. Liệt kê & giải mã xem lại
// cargo run -- list
// cargo run -- get github

// # 4. Thử nhập sai mật khẩu chính để kiểm tra ConstantTimeEq chặn lại
// $env:VAULT_PASS = "WrongPass"
// cargo run -- get github

// Sang Bước 2 (bước cuối của cli-pass-manager): bổ sung 2FA TOTP (RFC 6238) (lưu khóa Base32 đã mã hóa AES-256-GCM trong bảng riêng totp_entries để tương thích ngược với vault.db từ Bước 1, sinh mã 6 chữ số kèm đếm ngược 30 giây) và lệnh gen [length] sinh mật khẩu ngẫu nhiên mật mã bằng OsRng.

use aes_gcm::{
    aead::{Aead, KeyInit, Payload},
    Aes256Gcm, Nonce,
};
use argon2::Argon2;
use rand::{rngs::OsRng, Rng, RngCore}; // [M] Thêm Rng để chọn ký tự ngẫu nhiên cho lệnh gen
use rusqlite::{params, Connection};
use sha2::{Digest, Sha256};
use std::env;
use std::error::Error;
use std::time::{SystemTime, UNIX_EPOCH}; // [M] Tính số giây còn lại của chu kỳ TOTP 30s
use subtle::ConstantTimeEq;
use totp_rs::{Algorithm, Secret, TOTP}; // [M] Thư viện TOTP chuẩn RFC 6238
use zeroize::Zeroize;

const DB_PATH: &str = "vault.db";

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

fn derive_master_key(password: &str, salt: &[u8; 16]) -> Result<[u8; 32], Box<dyn Error>> {
    let mut key = [0u8; 32];
    Argon2::default()
        .hash_password_into(password.as_bytes(), salt, &mut key)
        .map_err(|e| format!("Argon2id KDF that bai: {e}"))?;
    Ok(key)
}

fn compute_verifier(master_key: &[u8; 32]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(b"cli-pass-manager-verifier-v1:");
    hasher.update(master_key);
    hasher.finalize().into()
}

// [M] Đảm bảo bảng totp_entries tồn tại (tương thích ngược với vault.db tạo từ Bước 1)
fn ensure_totp_table(conn: &Connection) -> Result<(), Box<dyn Error>> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS totp_entries (
            service    TEXT PRIMARY KEY,
            nonce      BLOB NOT NULL,
            ciphertext BLOB NOT NULL
        );",
    )?;
    Ok(())
}

fn unlock_vault() -> Result<(Connection, [u8; 32]), Box<dyn Error>> {
    let conn = Connection::open(DB_PATH)?;
    ensure_totp_table(&conn)?; // [M]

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
    pw.zeroize();

    let computed = compute_verifier(&master_key);
    let is_valid: bool = computed.ct_eq(&stored_verifier).into();
    if !is_valid {
        master_key.zeroize();
        return Err("SAI MASTER PASSWORD! Tu choi mo khoa vault.".into());
    }

    Ok((conn, master_key))
}

// =========================================================================
// 1. INIT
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
    ensure_totp_table(&conn)?; // [M]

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

    println!("[INIT OK] Da tao vault bao mat tai '{DB_PATH}' (Argon2id + AES-256-GCM + TOTP).");
    Ok(())
}

// =========================================================================
// 2. ADD / GET / LIST / DEL (Mật khẩu)
// =========================================================================
fn cmd_add(service: &str, username: &str, secret: &str) -> Result<(), Box<dyn Error>> {
    let (conn, mut master_key) = unlock_vault()?;
    let cipher =
        Aes256Gcm::new_from_slice(&master_key).map_err(|_| "Khoi tao AES-256-GCM that bai")?;
    master_key.zeroize();

    let mut nonce_bytes = [0u8; 12];
    OsRng.fill_bytes(&mut nonce_bytes);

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
    let _ = conn.execute(
        "DELETE FROM totp_entries WHERE service = ?1",
        params![service],
    );
    if affected > 0 {
        println!("[DEL OK] Da xoa '{service}' khoi vault.");
    } else {
        println!("[DEL] Khong tim thay '{service}'.");
    }
    Ok(())
}

// =========================================================================
// 3. [M] 2FA TOTP (RFC 6238): Lưu khóa Base32 mã hóa & sinh mã 6 chữ số
// =========================================================================
fn cmd_totp_add(service: &str, base32_secret: &str) -> Result<(), Box<dyn Error>> {
    // Kiểm tra nhanh định dạng Base32 hợp lệ trước khi mã hóa lưu vào DB
    let clean_secret = base32_secret.trim().replace(' ', "").to_ascii_uppercase();
    let mut raw_bytes = Secret::Encoded(clean_secret.clone())
        .to_bytes()
        .map_err(|e| format!("Khoa TOTP Base32 khong hop le: {e:?}"))?;
    raw_bytes.zeroize();

    let (conn, mut master_key) = unlock_vault()?;
    let cipher =
        Aes256Gcm::new_from_slice(&master_key).map_err(|_| "Khoi tao AES-256-GCM that bai")?;
    master_key.zeroize();

    let mut nonce_bytes = [0u8; 12];
    OsRng.fill_bytes(&mut nonce_bytes);

    let aad = format!("totp:{service}");
    let ciphertext = cipher
        .encrypt(
            Nonce::from_slice(&nonce_bytes),
            Payload {
                msg: clean_secret.as_bytes(),
                aad: aad.as_bytes(),
            },
        )
        .map_err(|_| "Ma hoa khoa TOTP that bai")?;

    conn.execute(
        "INSERT OR REPLACE INTO totp_entries (service, nonce, ciphertext)
         VALUES (?1, ?2, ?3)",
        params![service, nonce_bytes.as_slice(), ciphertext.as_slice()],
    )?;

    println!("[TOTP ADD OK] Da luu & ma hoa khoa 2FA TOTP cho '{service}'.");
    Ok(())
}

fn cmd_totp_code(service: &str) -> Result<(), Box<dyn Error>> {
    let (conn, mut master_key) = unlock_vault()?;
    let cipher =
        Aes256Gcm::new_from_slice(&master_key).map_err(|_| "Khoi tao AES-256-GCM that bai")?;
    master_key.zeroize();

    let (nonce_vec, ciphertext): (Vec<u8>, Vec<u8>) = conn
        .query_row(
            "SELECT nonce, ciphertext FROM totp_entries WHERE service = ?1",
            params![service],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(|_| format!("Chua luu khoa 2FA TOTP cho '{service}'."))?;

    let aad = format!("totp:{service}");
    let mut plain = cipher
        .decrypt(
            Nonce::from_slice(&nonce_vec),
            Payload {
                msg: ciphertext.as_slice(),
                aad: aad.as_bytes(),
            },
        )
        .map_err(|_| "GIAI MA TOTP THAT BAI! Du lieu da bi chinh sua.")?;

    let base32_str = String::from_utf8_lossy(&plain).to_string();
    plain.zeroize();

    let secret_bytes = Secret::Encoded(base32_str)
        .to_bytes()
        .map_err(|e| format!("Loi giai ma Base32: {e:?}"))?;

    // Dùng new_unchecked để hỗ trợ cả khóa test ngắn (<128 bit) lẫn khóa thực tế chuẩn RFC 6238
    let totp = TOTP::new_unchecked(Algorithm::SHA1, 6, 1, 30, secret_bytes);
    let code = totp.generate_current()?;

    let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
    let remaining = 30 - (now % 30);

    println!("Service   : {service}");
    println!("TOTP Code : {code} (het han sau {remaining}s)");
    Ok(())
}

// =========================================================================
// 4. [M] GEN: Sinh mật khẩu ngẫu nhiên mật mã từ OsRng
// =========================================================================
fn cmd_gen(length: usize) {
    const CHARSET: &[u8] =
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789!@#$%^&*()-_=+";
    let len = length.clamp(8, 128);
    let mut rng = OsRng;
    let password: String = (0..len)
        .map(|_| {
            let idx = rng.gen_range(0..CHARSET.len());
            CHARSET[idx] as char
        })
        .collect();
    println!("{password}");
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
        // [M] Các lệnh 2FA TOTP và sinh mật khẩu
        "totp-add" => {
            if args.len() < 3 {
                return Err("Cach dung: cargo run -- totp-add <service> <base32_secret>".into());
            }
            cmd_totp_add(&args[1], &args[2])?;
        }
        "totp" => {
            if args.len() < 2 {
                return Err("Cach dung: cargo run -- totp <service>".into());
            }
            cmd_totp_code(&args[1])?;
        }
        "gen" => {
            let len = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(20);
            cmd_gen(len);
        }
        _ => {
            println!("cli-pass-manager v2 - Argon2id + AES-256-GCM + SQLite + TOTP 2FA");
            println!("Cach dung:");
            println!("  1) Khoi tao  : cargo run -- init");
            println!("  2) Them      : cargo run -- add <service> <username> <password>");
            println!("  3) Xem       : cargo run -- get <service>");
            println!("  4) Liet ke   : cargo run -- list");
            println!("  5) Xoa       : cargo run -- del <service>");
            println!("  6) Them 2FA  : cargo run -- totp-add <service> <base32_secret>");
            println!("  7) Lay ma 2FA: cargo run -- totp <service>");
            println!("  8) Sinh pass : cargo run -- gen [do_dai_mac_dinh_20]");
        }
    }
    Ok(())
}

// 3. Chạy và kiểm chứng 2FA TOTP + gen
// $env:VAULT_PASS = "MasterSecret#2026"

// # 1. Khởi tạo vault.db
// cargo run -- init

// # 2. Lưu khóa 2FA và lấy mã 6 chữ số
// cargo run -- totp-add github JBSWY3DPEHPK3PXP
// cargo run -- totp github

// Sang Bước 2 của file-vault: hỗ trợ kéo-thả (Drag & Drop) file trực tiếp lên file chạy .exe (tự nhận diện .vault để mở khóa, file thường để khóa lại) và thêm cờ --delete (-d) để xóa file nguồn sau khi ghi xong file đích.

use aes_gcm::aead::rand_core::RngCore;
use aes_gcm::aead::{Aead, KeyInit, OsRng};
use aes_gcm::{Aes256Gcm, Nonce};
use argon2::Argon2;
use std::env;
use std::fs;
use std::io::{self, Write}; // [M] Dùng để in thông báo và tạm dừng cửa sổ khi chạy bằng kéo-thả
use std::path::{Path, PathBuf};

const MAGIC_HEADER: &[u8; 4] = b"RVLT";
const SALT_LEN: usize = 16;
const NONCE_LEN: usize = 12;
const HEADER_LEN: usize = 4 + SALT_LEN + NONCE_LEN;

fn derive_key(password: &str, salt: &[u8]) -> Result<[u8; 32], String> {
    let mut key = [0_u8; 32];
    Argon2::default()
        .hash_password_into(password.as_bytes(), salt, &mut key)
        .map_err(|e| format!("Loi dan xuat khoa Argon2: {e}"))?;
    Ok(key)
}

fn ask_password(confirm: bool) -> Result<String, Box<dyn std::error::Error>> {
    let pw = rpassword::prompt_password("Nhap mat khau: ")?;
    if pw.is_empty() {
        return Err("Mat khau khong duoc de trong!".into());
    }
    if confirm {
        let pw2 = rpassword::prompt_password("Xac nhan mat khau: ")?;
        if pw != pw2 {
            return Err("Mat khau xac nhan khong khop!".into());
        }
    }
    Ok(pw)
}

fn is_vault_file(path: &Path) -> bool {
    // [M] Kiểm tra đuôi .vault (không phân biệt hoa/thường)
    path.extension()
        .and_then(|e| e.to_str())
        .map(|ext| ext.eq_ignore_ascii_case("vault"))
        .unwrap_or(false)
}

fn wait_enter() {
    // [M] Giữ cửa sổ console mở sau khi kéo-thả file lên file .exe
    print!("\nNhan Enter de dong cua so...");
    let _ = io::stdout().flush();
    let mut line = String::new();
    let _ = io::stdin().read_line(&mut line);
}

fn lock_file(
    input_path: &Path,
    delete_source: bool,
) -> Result<PathBuf, Box<dyn std::error::Error>> {
    // [M] Thêm cờ xóa file gốc
    let plaintext = fs::read(input_path)?;
    let password = ask_password(true)?;

    let mut salt = [0_u8; SALT_LEN];
    let mut nonce_bytes = [0_u8; NONCE_LEN];
    OsRng.fill_bytes(&mut salt);
    OsRng.fill_bytes(&mut nonce_bytes);

    let key = derive_key(&password, &salt)?;
    let cipher =
        Aes256Gcm::new_from_slice(&key).map_err(|e| format!("Loi khoi tao khoa AES: {e}"))?;
    let nonce = Nonce::from_slice(&nonce_bytes);

    let ciphertext = cipher
        .encrypt(nonce, plaintext.as_ref())
        .map_err(|e| format!("Loi ma hoa du lieu: {e}"))?;

    let mut output_bytes = Vec::with_capacity(HEADER_LEN + ciphertext.len());
    output_bytes.extend_from_slice(MAGIC_HEADER);
    output_bytes.extend_from_slice(&salt);
    output_bytes.extend_from_slice(&nonce_bytes);
    output_bytes.extend_from_slice(&ciphertext);

    let mut out_path = input_path.as_os_str().to_os_string();
    out_path.push(".vault");
    let out_path = PathBuf::from(out_path);

    fs::write(&out_path, &output_bytes)?;
    if delete_source {
        // [M] Chỉ xóa file gốc sau khi file .vault đã ghi thành công
        fs::remove_file(input_path)?;
    }
    Ok(out_path)
}

fn unlock_file(
    vault_path: &Path,
    delete_source: bool,
) -> Result<PathBuf, Box<dyn std::error::Error>> {
    // [M] Thêm cờ xóa file .vault
    let raw = fs::read(vault_path)?;
    if raw.len() < HEADER_LEN || &raw[..4] != MAGIC_HEADER {
        return Err("File khong dung dinh dang Rust Vault (.vault)!".into());
    }

    let salt = &raw[4..4 + SALT_LEN];
    let nonce_bytes = &raw[4 + SALT_LEN..HEADER_LEN];
    let ciphertext = &raw[HEADER_LEN..];

    let password = ask_password(false)?;
    let key = derive_key(&password, salt)?;
    let cipher =
        Aes256Gcm::new_from_slice(&key).map_err(|e| format!("Loi khoi tao khoa AES: {e}"))?;
    let nonce = Nonce::from_slice(nonce_bytes);

    let plaintext = cipher
        .decrypt(nonce, ciphertext)
        .map_err(|_| "Sai mat khau hoac file da bi chinh sua/hong!")?;

    let out_path = if is_vault_file(vault_path) {
        // [M] Dùng hàm kiểm tra không phân biệt hoa/thường
        vault_path.with_extension("")
    } else {
        vault_path.with_extension("unlocked")
    };

    fs::write(&out_path, &plaintext)?;
    if delete_source {
        // [M] Chỉ xóa file .vault sau khi file gốc đã khôi phục xong
        fs::remove_file(vault_path)?;
    }
    Ok(out_path)
}

fn handle_dropped_path(path: &Path, delete_source: bool) -> Result<(), Box<dyn std::error::Error>> {
    // [M] Tự chọn khóa hoặc mở khóa theo đuôi file
    if !path.is_file() {
        return Err(format!("Duong dan khong phai la file hop le: {}", path.display()).into());
    }
    if is_vault_file(path) {
        println!(
            "[AUTO] Phat hien file .vault -> Mo khoa: {}",
            path.display()
        );
        let out = unlock_file(path, delete_source)?;
        println!("[OK] Da mo khoa file -> {}", out.display());
    } else {
        println!("[AUTO] Phat hien file thuong -> Khoa: {}", path.display());
        let out = lock_file(path, delete_source)?;
        println!("[OK] Da khoa file -> {}", out.display());
    }
    Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = env::args().collect();
    let mut delete_source = false; // [M] Cờ bật khi truyền --delete hoặc -d ở bất kỳ vị trí nào
    let mut positional: Vec<&str> = Vec::new(); // [M] Danh sách tham số không phải cờ tùy chọn

    for arg in args.iter().skip(1) {
        // [M] Tách riêng cờ -d/--delete khỏi lệnh và đường dẫn
        match arg.as_str() {
            "--delete" | "-d" => delete_source = true,
            other => positional.push(other),
        }
    }

    match positional.as_slice() {
        ["lock", file] => {
            let out = lock_file(Path::new(file), delete_source)?; // [M]
            println!("[OK] Da khoa file -> {}", out.display());
        }
        ["unlock", file] => {
            let out = unlock_file(Path::new(file), delete_source)?; // [M]
            println!("[OK] Da mo khoa file -> {}", out.display());
        }
        [dropped] if *dropped != "lock" && *dropped != "unlock" => {
            // [M] Khi kéo-thả file lên file-vault.exe, Windows truyền thẳng đường dẫn làm tham số 1
            if let Err(e) = handle_dropped_path(Path::new(dropped), delete_source) {
                eprintln!("[LOI] {e}");
            }
            wait_enter();
        }
        _ => {
            eprintln!("Cach dung:");
            eprintln!("  cargo run -- lock <file> [--delete | -d]"); // [M]
            eprintln!("  cargo run -- unlock <file.vault> [--delete | -d]"); // [M]
            eprintln!("  Hoac keo-tha truc tiep file len file-vault.exe"); // [M]
        }
    }

    Ok(())
}

// 2. Chạy và kiểm tra
// # 1. Khóa file và tự xóa file gốc sau khi tạo secret.txt.vault
// "Du lieu test buoc 2" | Out-File -Encoding utf8 secret.txt
// cargo run -- lock secret.txt -d

// # 2. Mở khóa lại và tự xóa file .vault sau khi giải mã xong
// cargo run -- unlock secret.txt.vault --delete
// Get-Content secret.txt

// # 3. Build bản release rồi thử kéo-thả 1 file trực tiếp vào target\release\file-vault.exe
// cargo build --release
// explorer .\target\release

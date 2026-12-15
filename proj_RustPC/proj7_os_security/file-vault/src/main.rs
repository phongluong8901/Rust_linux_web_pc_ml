// Sang Bước 3 (bước cuối của file-vault): hỗ trợ đóng gói và mã hóa đệ quy cả thư mục thành một file <ten_thu_muc>.vault duy nhất (giữ nguyên toàn bộ cây thư mục con, file bên trong và chống lỗi đường dẫn thoát thư mục gốc khi giải mã).

use aes_gcm::aead::rand_core::RngCore;
use aes_gcm::aead::{Aead, KeyInit, OsRng};
use aes_gcm::{Aes256Gcm, Nonce};
use argon2::Argon2;
use std::env;
use std::fs;
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf}; // [M] Thêm Component để kiểm tra an toàn đường dẫn khi giải nén thư mục

const MAGIC_FILE_HEADER: &[u8; 4] = b"RVLT"; // [M] Đổi tên rõ nghĩa: header dành cho 1 file đơn lẻ
const MAGIC_DIR_HEADER: &[u8; 4] = b"RVLD"; // [M] Header nhận diện gói vault chứa cả thư mục (Rust Vault Directory)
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
    path.extension()
        .and_then(|e| e.to_str())
        .map(|ext| ext.eq_ignore_ascii_case("vault"))
        .unwrap_or(false)
}

fn wait_enter() {
    print!("\nNhan Enter de dong cua so...");
    let _ = io::stdout().flush();
    let mut line = String::new();
    let _ = io::stdin().read_line(&mut line);
}

// [M] Tạo đường dẫn `<ten>.vault` an toàn kể cả khi đường dẫn thư mục có dấu `\` ở cuối
fn vault_path_for(input_path: &Path) -> PathBuf {
    let mut base = input_path.as_os_str().to_string_lossy().into_owned();
    while base.ends_with('\\') || base.ends_with('/') {
        base.pop();
    }
    base.push_str(".vault");
    PathBuf::from(base)
}

// [M] Hàm dùng chung mã hóa mảng byte (file hoặc gói thư mục) với header truyền vào
fn encrypt_with_header(
    magic: &[u8; 4],
    plaintext: &[u8],
    password: &str,
) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let mut salt = [0_u8; SALT_LEN];
    let mut nonce_bytes = [0_u8; NONCE_LEN];
    OsRng.fill_bytes(&mut salt);
    OsRng.fill_bytes(&mut nonce_bytes);

    let key = derive_key(password, &salt)?;
    let cipher =
        Aes256Gcm::new_from_slice(&key).map_err(|e| format!("Loi khoi tao khoa AES: {e}"))?;
    let nonce = Nonce::from_slice(&nonce_bytes);

    let ciphertext = cipher
        .encrypt(nonce, plaintext)
        .map_err(|e| format!("Loi ma hoa du lieu: {e}"))?;

    let mut output_bytes = Vec::with_capacity(HEADER_LEN + ciphertext.len());
    output_bytes.extend_from_slice(magic);
    output_bytes.extend_from_slice(&salt);
    output_bytes.extend_from_slice(&nonce_bytes);
    output_bytes.extend_from_slice(&ciphertext);
    Ok(output_bytes)
}

// [M] Đệ quy gom toàn bộ thư mục con & file thành luồng byte nhị phân kèm đường dẫn tương đối
fn collect_dir_entries(
    root: &Path,
    current: &Path,
    out: &mut Vec<u8>,
    count: &mut u32,
) -> Result<(), Box<dyn std::error::Error>> {
    for entry in fs::read_dir(current)? {
        let entry = entry?;
        let path = entry.path();
        let file_type = entry.file_type()?;
        let rel = path.strip_prefix(root)?;
        let rel_str = rel.to_string_lossy().replace('\\', "/");
        let rel_bytes = rel_str.as_bytes();

        if file_type.is_dir() {
            out.push(0); // 0 = đánh dấu thư mục con (giữ được cả thư mục rỗng)
            out.extend_from_slice(&(rel_bytes.len() as u32).to_le_bytes());
            out.extend_from_slice(rel_bytes);
            *count += 1;
            collect_dir_entries(root, &path, out, count)?;
        } else if file_type.is_file() {
            let data = fs::read(&path)?;
            out.push(1); // 1 = đánh dấu file thường
            out.extend_from_slice(&(rel_bytes.len() as u32).to_le_bytes());
            out.extend_from_slice(rel_bytes);
            out.extend_from_slice(&(data.len() as u64).to_le_bytes());
            out.extend_from_slice(&data);
            *count += 1;
        }
    }
    Ok(())
}

// [M] Đóng gói toàn bộ cây thư mục thành 1 buffer duy nhất trước khi mã hóa AES-256-GCM
fn pack_directory(dir_path: &Path) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let mut body = Vec::new();
    let mut count = 0_u32;
    collect_dir_entries(dir_path, dir_path, &mut body, &mut count)?;

    let mut archive = Vec::with_capacity(4 + body.len());
    archive.extend_from_slice(&count.to_le_bytes());
    archive.extend_from_slice(&body);
    Ok(archive)
}

// [M] Kiểm tra đường dẫn tương đối bên trong gói vault, chặn `..` để chống ghi đè ra ngoài thư mục đích
fn sanitize_rel_path(rel_str: &str) -> Result<PathBuf, Box<dyn std::error::Error>> {
    let mut clean = PathBuf::new();
    for comp in Path::new(rel_str).components() {
        match comp {
            Component::Normal(part) => clean.push(part),
            Component::CurDir => {}
            _ => {
                return Err(format!("Duong dan khong an toan trong goi vault: '{rel_str}'").into())
            }
        }
    }
    Ok(clean)
}

// [M] Giải nén buffer nhị phân khôi phục nguyên vẹn cấu trúc thư mục và các file bên trong
fn unpack_directory(archive: &[u8], out_dir: &Path) -> Result<(), Box<dyn std::error::Error>> {
    if archive.len() < 4 {
        return Err("Du lieu goi thu muc bi hong!".into());
    }
    let count = u32::from_le_bytes(archive[0..4].try_into()?) as usize;
    let mut pos = 4_usize;

    fs::create_dir_all(out_dir)?;

    for _ in 0..count {
        if pos + 5 > archive.len() {
            return Err("Du lieu goi thu muc bi cat cut!".into());
        }
        let kind = archive[pos];
        pos += 1;

        let path_len = u32::from_le_bytes(archive[pos..pos + 4].try_into()?) as usize;
        pos += 4;
        if pos + path_len > archive.len() {
            return Err("Loi doc ten file trong goi thu muc!".into());
        }
        let rel_str = std::str::from_utf8(&archive[pos..pos + path_len])?;
        pos += path_len;

        let safe_rel = sanitize_rel_path(rel_str)?;
        let target = out_dir.join(safe_rel);

        if kind == 0 {
            fs::create_dir_all(&target)?;
        } else if kind == 1 {
            if pos + 8 > archive.len() {
                return Err("Loi doc kich thuoc file trong goi thu muc!".into());
            }
            let data_len = u64::from_le_bytes(archive[pos..pos + 8].try_into()?) as usize;
            pos += 8;
            if pos + data_len > archive.len() {
                return Err("Loi doc noi dung file trong goi thu muc!".into());
            }
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::write(&target, &archive[pos..pos + data_len])?;
            pos += data_len;
        } else {
            return Err("Loai muc khong hop le trong goi thu muc!".into());
        }
    }
    Ok(())
}

// [M] Hỗ trợ khóa cả file đơn lẻ lẫn cả thư mục
fn lock_target(
    input_path: &Path,
    delete_source: bool,
) -> Result<PathBuf, Box<dyn std::error::Error>> {
    if !input_path.exists() {
        return Err(format!("Khong tim thay duong dan: {}", input_path.display()).into());
    }

    let password = ask_password(true)?;
    let out_path = vault_path_for(input_path);

    if input_path.is_dir() {
        let archive = pack_directory(input_path)?; // [M] Đóng gói cả thư mục
        let encrypted = encrypt_with_header(MAGIC_DIR_HEADER, &archive, &password)?; // [M]
        fs::write(&out_path, &encrypted)?;
        if delete_source {
            fs::remove_dir_all(input_path)?; // [M] Xóa thư mục gốc sau khi khóa thành công
        }
    } else {
        let plaintext = fs::read(input_path)?;
        let encrypted = encrypt_with_header(MAGIC_FILE_HEADER, &plaintext, &password)?; // [M]
        fs::write(&out_path, &encrypted)?;
        if delete_source {
            fs::remove_file(input_path)?;
        }
    }

    Ok(out_path)
}

// [M] Tự động nhận diện header RVLT (file) hay RVLD (thư mục) để mở khóa tương ứng
fn unlock_target(
    vault_path: &Path,
    delete_source: bool,
) -> Result<PathBuf, Box<dyn std::error::Error>> {
    let raw = fs::read(vault_path)?;
    if raw.len() < HEADER_LEN {
        return Err("File khong dung dinh dang Rust Vault (.vault)!".into());
    }

    let magic = &raw[..4];
    if magic != MAGIC_FILE_HEADER && magic != MAGIC_DIR_HEADER {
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
        vault_path.with_extension("")
    } else {
        vault_path.with_extension("unlocked")
    };

    if magic == MAGIC_DIR_HEADER {
        if out_path.exists() {
            return Err(format!(
                "Thu muc dich '{}' da ton tai! Hay xoa hoac doi ten truoc khi mo khoa.",
                out_path.display()
            )
            .into());
        }
        unpack_directory(&plaintext, &out_path)?; // [M] Khôi phục nguyên cây thư mục
    } else {
        fs::write(&out_path, &plaintext)?;
    }

    if delete_source {
        fs::remove_file(vault_path)?;
    }
    Ok(out_path)
}

fn handle_dropped_path(path: &Path, delete_source: bool) -> Result<(), Box<dyn std::error::Error>> {
    if !path.exists() {
        // [M] Chấp nhận cả file và thư mục khi kéo-thả
        return Err(format!("Duong dan khong ton tai: {}", path.display()).into());
    }
    if path.is_file() && is_vault_file(path) {
        println!(
            "[AUTO] Phat hien file .vault -> Mo khoa: {}",
            path.display()
        );
        let out = unlock_target(path, delete_source)?; // [M]
        println!("[OK] Da mo khoa -> {}", out.display());
    } else {
        let kind = if path.is_dir() { "thu muc" } else { "file" }; // [M]
        println!("[AUTO] Phat hien {kind} -> Khoa: {}", path.display()); // [M]
        let out = lock_target(path, delete_source)?; // [M]
        println!("[OK] Da khoa {kind} -> {}", out.display()); // [M]
    }
    Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = env::args().collect();
    let mut delete_source = false;
    let mut positional: Vec<&str> = Vec::new();

    for arg in args.iter().skip(1) {
        match arg.as_str() {
            "--delete" | "-d" => delete_source = true,
            other => positional.push(other),
        }
    }

    match positional.as_slice() {
        ["lock", target] => {
            let out = lock_target(Path::new(target), delete_source)?; // [M]
            println!("[OK] Da khoa -> {}", out.display());
        }
        ["unlock", target] => {
            let out = unlock_target(Path::new(target), delete_source)?; // [M]
            println!("[OK] Da mo khoa -> {}", out.display());
        }
        [dropped] if *dropped != "lock" && *dropped != "unlock" => {
            if let Err(e) = handle_dropped_path(Path::new(dropped), delete_source) {
                eprintln!("[LOI] {e}");
            }
            wait_enter();
        }
        _ => {
            eprintln!("Cach dung:");
            eprintln!("  cargo run -- lock <file_hoac_thu_muc> [--delete | -d]"); // [M]
            eprintln!("  cargo run -- unlock <duong_dan.vault> [--delete | -d]"); // [M]
            eprintln!("  Hoac keo-tha truc tiep file/thu muc len file-vault.exe");
            // [M]
        }
    }

    Ok(())
}

// 2. Chạy và kiểm tra
// # 1. Tạo thư mục mẫu nhiều tầng để test
// New-Item -ItemType Directory -Force secret_folder\sub | Out-Null
// "Ghi chu mat" | Out-File -Encoding utf8 secret_folder\note.txt
// "API_KEY=xyz999" | Out-File -Encoding utf8 secret_folder\sub\env.txt

// # 2. Mã hóa cả thư mục thành secret_folder.vault và xóa thư mục gốc (-d)
// cargo run -- lock secret_folder -d

// # 3. Giải mã lại secret_folder.vault -> khôi phục nguyên cây thư mục
// cargo run -- unlock secret_folder.vault -d
// Get-ChildItem -Recurse secret_folder
// Get-Content secret_folder\sub\env.txt

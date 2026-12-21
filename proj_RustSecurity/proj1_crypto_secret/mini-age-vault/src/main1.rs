use chacha20poly1305::{
    aead::{Aead, KeyInit},
    ChaCha20Poly1305, Nonce,
};
use hkdf::Hkdf;
use rand::{rngs::OsRng, RngCore};
use sha2::Sha256;
use std::env;
use std::error::Error;
use std::fs;
use x25519_dalek::{EphemeralSecret, PublicKey, StaticSecret};
use zeroize::Zeroize;

// Định dạng tệp mã hóa:
// [MAGIC: 8B "MINIAGE1"][EPHEMERAL_PUB: 32B][NONCE: 12B][CIPHERTEXT + 16B Poly1305 TAG]
const MAGIC: &[u8; 8] = b"MINIAGE1";
const HKDF_INFO: &[u8] = b"mini-age-vault-v1-chacha20poly1305";

// Giải mã chuỗi hex 64 ký tự thành mảng 32 byte khóa X25519
fn parse_key_hex(hex_str: &str) -> Result<[u8; 32], Box<dyn Error>> {
    let bytes = hex::decode(hex_str.trim())?;
    if bytes.len() != 32 {
        return Err(format!(
            "Khoa phai dai dung 32 byte (64 ky tu hex), nhan {} byte",
            bytes.len()
        )
        .into());
    }
    let mut arr = [0u8; 32];
    arr.copy_from_slice(&bytes);
    Ok(arr)
}

// Dẫn xuất khóa đối xứng 32 byte từ Shared Secret bằng HKDF-SHA256
// Gắn cả 2 khóa công khai (ephemeral_pub || recipient_pub) làm salt để chống tấn công đổi khóa
fn derive_file_key(
    shared_secret: &[u8; 32],
    ephemeral_pub: &[u8; 32],
    recipient_pub: &[u8; 32],
) -> Result<[u8; 32], Box<dyn Error>> {
    let mut salt = [0u8; 64];
    salt[..32].copy_from_slice(ephemeral_pub);
    salt[32..].copy_from_slice(recipient_pub);

    let hk = Hkdf::<Sha256>::new(Some(&salt), shared_secret);
    let mut file_key = [0u8; 32];
    hk.expand(HKDF_INFO, &mut file_key)
        .map_err(|_| "HKDF expand that bai")?;
    Ok(file_key)
}

// =========================================================================
// 1. KEYGEN: Sinh cặp khóa X25519 (Private Key + Public Key) từ OsRng
// =========================================================================
fn cmd_keygen(out_prefix: Option<&str>) -> Result<(), Box<dyn Error>> {
    let secret = StaticSecret::random_from_rng(OsRng);
    let public = PublicKey::from(&secret);

    let mut priv_bytes = secret.to_bytes();
    let priv_hex = hex::encode(priv_bytes);
    let pub_hex = hex::encode(public.as_bytes());
    priv_bytes.zeroize(); // Xóa bản sao khóa bí mật khỏi stack

    if let Some(prefix) = out_prefix {
        let priv_path = format!("{prefix}.key");
        let pub_path = format!("{prefix}.pub");
        fs::write(&priv_path, format!("{priv_hex}\n"))?;
        fs::write(&pub_path, format!("{pub_hex}\n"))?;
        println!("[KEYGEN OK] Da luu cap khoa:");
        println!("  Private Key (GIU BI MAT): {priv_path}");
        println!("  Public Key  (CHIA SE)   : {pub_path}");
    } else {
        println!("PUBLIC_KEY ={pub_hex}");
        println!("PRIVATE_KEY={priv_hex}");
    }
    Ok(())
}

// =========================================================================
// 2. ENCRYPT: Mã hóa lai (Ephemeral X25519 + HKDF-SHA256 + ChaCha20-Poly1305)
// =========================================================================
fn cmd_encrypt(pub_key_input: &str, in_path: &str, out_path: &str) -> Result<(), Box<dyn Error>> {
    // Cho phép truyền trực tiếp chuỗi hex hoặc đường dẫn tới file .pub
    let pub_hex = if fs::metadata(pub_key_input).is_ok() {
        fs::read_to_string(pub_key_input)?
    } else {
        pub_key_input.to_string()
    };
    let recipient_pub_bytes = parse_key_hex(&pub_hex)?;
    let recipient_pub = PublicKey::from(recipient_pub_bytes);

    let plaintext = fs::read(in_path)?;

    // Mỗi lần mã hóa tạo 1 cặp khóa tạm thời (Ephemeral) mới -> đảm bảo Forward Secrecy
    let ephemeral_secret = EphemeralSecret::random_from_rng(OsRng);
    let ephemeral_pub = PublicKey::from(&ephemeral_secret);
    let shared = ephemeral_secret.diffie_hellman(&recipient_pub);

    let mut shared_bytes = *shared.as_bytes();
    let mut file_key = derive_file_key(
        &shared_bytes,
        ephemeral_pub.as_bytes(),
        &recipient_pub_bytes,
    )?;
    shared_bytes.zeroize();

    // Sinh Nonce 96-bit (12 byte) ngẫu nhiên từ OsRng
    let mut nonce_bytes = [0u8; 12];
    OsRng.fill_bytes(&mut nonce_bytes);

    let cipher = ChaCha20Poly1305::new_from_slice(&file_key)
        .map_err(|_| "Khoi tao ChaCha20Poly1305 that bai")?;
    file_key.zeroize(); // Xóa khóa đối xứng ngay khi đã nạp vào cipher

    let ciphertext = cipher
        .encrypt(Nonce::from_slice(&nonce_bytes), plaintext.as_ref())
        .map_err(|_| "Ma hoa that bai")?;

    // Đóng gói ra tệp đích: MAGIC (8B) + EPHEMERAL_PUB (32B) + NONCE (12B) + CIPHERTEXT
    let mut out = Vec::with_capacity(8 + 32 + 12 + ciphertext.len());
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(ephemeral_pub.as_bytes());
    out.extend_from_slice(&nonce_bytes);
    out.extend_from_slice(&ciphertext);
    fs::write(out_path, &out)?;

    println!(
        "[ENCRYPT OK] {in_path} ({} B) -> {out_path} ({} B)",
        plaintext.len(),
        out.len()
    );
    Ok(())
}

// =========================================================================
// 3. DECRYPT: Giải mã & xác thực toàn vẹn Poly1305 Tag
// =========================================================================
fn cmd_decrypt(priv_key_input: &str, in_path: &str, out_path: &str) -> Result<(), Box<dyn Error>> {
    let priv_hex = if fs::metadata(priv_key_input).is_ok() {
        fs::read_to_string(priv_key_input)?
    } else {
        priv_key_input.to_string()
    };
    let mut priv_bytes = parse_key_hex(&priv_hex)?;
    let recipient_secret = StaticSecret::from(priv_bytes);
    priv_bytes.zeroize();
    let recipient_pub = PublicKey::from(&recipient_secret);

    let data = fs::read(in_path)?;
    // Header tối thiểu: 8 (magic) + 32 (ephemeral_pub) + 12 (nonce) + 16 (Poly1305 tag) = 68 byte
    if data.len() < 68 || &data[..8] != MAGIC {
        return Err("Tep khong dung dinh dang MINIAGE1 hoac bi cat cut".into());
    }

    let mut ephemeral_pub_bytes = [0u8; 32];
    ephemeral_pub_bytes.copy_from_slice(&data[8..40]);
    let ephemeral_pub = PublicKey::from(ephemeral_pub_bytes);

    let nonce_bytes = &data[40..52];
    let ciphertext = &data[52..];

    // Tính lại Shared Secret từ (Private Key người nhận + Ephemeral Public Key trong header)
    let shared = recipient_secret.diffie_hellman(&ephemeral_pub);
    let mut shared_bytes = *shared.as_bytes();
    let mut file_key = derive_file_key(
        &shared_bytes,
        &ephemeral_pub_bytes,
        recipient_pub.as_bytes(),
    )?;
    shared_bytes.zeroize();

    let cipher = ChaCha20Poly1305::new_from_slice(&file_key)
        .map_err(|_| "Khoi tao ChaCha20Poly1305 that bai")?;
    file_key.zeroize();

    // Nếu tệp bị sửa dù chỉ 1 bit hoặc sai khóa, hàm decrypt sẽ lập tức từ chối
    let plaintext = cipher
        .decrypt(Nonce::from_slice(nonce_bytes), ciphertext)
        .map_err(|_| "GIAI MA THAT BAI! Sai khoa bi mat hoac tep da bi chinh sua.")?;

    fs::write(out_path, &plaintext)?;
    println!(
        "[DECRYPT OK] {in_path} -> {out_path} ({} B, toan ven AEAD hop le)",
        plaintext.len()
    );
    Ok(())
}

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = env::args().skip(1).collect();
    let cmd = args.first().map(String::as_str).unwrap_or("help");

    match cmd {
        "keygen" => {
            let prefix = args.get(1).map(String::as_str);
            cmd_keygen(prefix)?;
        }
        "encrypt" => {
            if args.len() < 4 {
                return Err(
                    "Cach dung: cargo run -- encrypt <pub_file_hoac_hex> <in_file> <out_file>"
                        .into(),
                );
            }
            cmd_encrypt(&args[1], &args[2], &args[3])?;
        }
        "decrypt" => {
            if args.len() < 4 {
                return Err(
                    "Cach dung: cargo run -- decrypt <key_file_hoac_hex> <in_file> <out_file>"
                        .into(),
                );
            }
            cmd_decrypt(&args[1], &args[2], &args[3])?;
        }
        _ => {
            println!("mini-age-vault - Ma hoa tep lai X25519 + HKDF-SHA256 + ChaCha20-Poly1305");
            println!("Cach dung:");
            println!("  1) Sinh khoa : cargo run -- keygen [ten_file_prefix]");
            println!("  2) Ma hoa    : cargo run -- encrypt <alice.pub> <input> <output.age>");
            println!("  3) Giai ma   : cargo run -- decrypt <alice.key> <input.age> <output>");
        }
    }
    Ok(())
}

// 4. Chạy và kiểm tra
// # 1. Sinh cặp khóa alice.key (bí mật) và alice.pub (công khai)
// cargo run -- keygen alice

// # 2. Tạo 1 file bí mật mẫu và mã hóa bằng khóa công khai alice.pub
// "Bi mat cua he thong: API_KEY=sk-live-9999" | Out-File -Encoding utf8 secret.txt
// cargo run -- encrypt alice.pub secret.txt secret.txt.age

// # 3. Giải mã bằng khóa bí mật alice.key và đối chiếu nội dung
// cargo run -- decrypt alice.key secret.txt.age restored.txt
// Get-Content restored.txt

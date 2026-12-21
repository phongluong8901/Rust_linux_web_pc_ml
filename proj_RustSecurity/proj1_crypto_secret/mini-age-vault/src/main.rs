// Sang Bước 2 (bước cuối của mini-age-vault): nâng cấp lên kiến trúc chuẩn của age gồm Multi-recipient (1 tệp mã hóa cho nhiều người nhận cùng lúc) và Chunked Streaming AEAD 64 KB (đọc/ghi từng khối không ngốn RAM, gắn chunk_index + cờ is_last vào Nonce để chống tráo thứ tự và cắt cụt tệp).

use chacha20poly1305::{
    aead::{Aead, KeyInit},
    ChaCha20Poly1305, Nonce,
};
use hkdf::Hkdf;
use rand::{rngs::OsRng, RngCore};
use sha2::Sha256;
use std::env;
use std::error::Error;
use std::fs::{self, File};
use std::io::{BufReader, BufWriter, Read, Write}; // [M] Đọc/ghi streaming theo từng chunk 64 KB
use x25519_dalek::{EphemeralSecret, PublicKey, StaticSecret};
use zeroize::Zeroize;

// [M] Định dạng tệp MINIAGE2 (Multi-recipient + Streaming 64 KB):
// [MAGIC: 8B "MINIAGE2"]
// [NUM_RECIPIENTS: u16 BE]
// [RECIPIENT_STANZA x N]: mỗi stanza = [EPHEMERAL_PUB: 32B][WRAPPED_FILE_KEY: 48B (32B key + 16B tag)]
// [PAYLOAD_SALT: 16B]
// [CHUNKS...]: mỗi chunk = [CIPHER_LEN: u32 BE][CIPHERTEXT + 16B Poly1305 TAG]
const MAGIC_V2: &[u8; 8] = b"MINIAGE2";
const WRAP_INFO: &[u8] = b"mini-age-vault-v2-wrap-key";
const PAYLOAD_INFO: &[u8] = b"mini-age-vault-v2-payload-key";
const CHUNK_SIZE: usize = 64 * 1024; // [M] 64 KB mỗi khối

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

fn load_key_arg(arg: &str) -> Result<[u8; 32], Box<dyn Error>> {
    let hex_str = if fs::metadata(arg).is_ok() {
        fs::read_to_string(arg)?
    } else {
        arg.to_string()
    };
    parse_key_hex(&hex_str)
}

// Dẫn xuất wrap_key (dùng để bọc file_key cho từng người nhận)
fn derive_wrap_key(
    shared_secret: &[u8; 32],
    ephemeral_pub: &[u8; 32],
    recipient_pub: &[u8; 32],
) -> Result<[u8; 32], Box<dyn Error>> {
    let mut salt = [0u8; 64];
    salt[..32].copy_from_slice(ephemeral_pub);
    salt[32..].copy_from_slice(recipient_pub);

    let hk = Hkdf::<Sha256>::new(Some(&salt), shared_secret);
    let mut wrap_key = [0u8; 32];
    hk.expand(WRAP_INFO, &mut wrap_key)
        .map_err(|_| "HKDF expand wrap_key that bai")?;
    Ok(wrap_key)
}

// [M] Dẫn xuất payload_key từ (file_key + payload_salt 16B) cho luồng Streaming AEAD
fn derive_payload_key(file_key: &[u8; 32], salt: &[u8; 16]) -> Result<[u8; 32], Box<dyn Error>> {
    let hk = Hkdf::<Sha256>::new(Some(salt), file_key);
    let mut payload_key = [0u8; 32];
    hk.expand(PAYLOAD_INFO, &mut payload_key)
        .map_err(|_| "HKDF expand payload_key that bai")?;
    Ok(payload_key)
}

// [M] Tạo Nonce 12 byte cho từng chunk: [0, 0, 0, is_last (1B)][chunk_index: u64 BE (8B)]
// Nhờ gắn chunk_index và is_last vào Nonce, kẻ tấn công không thể tráo, lặp hay cắt bớt chunk cuối
fn make_chunk_nonce(chunk_index: u64, is_last: bool) -> [u8; 12] {
    let mut nonce = [0u8; 12];
    nonce[3] = if is_last { 1 } else { 0 };
    nonce[4..12].copy_from_slice(&chunk_index.to_be_bytes());
    nonce
}

// =========================================================================
// 1. KEYGEN
// =========================================================================
fn cmd_keygen(out_prefix: Option<&str>) -> Result<(), Box<dyn Error>> {
    let secret = StaticSecret::random_from_rng(OsRng);
    let public = PublicKey::from(&secret);

    let mut priv_bytes = secret.to_bytes();
    let priv_hex = hex::encode(priv_bytes);
    let pub_hex = hex::encode(public.as_bytes());
    priv_bytes.zeroize();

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
// 2. ENCRYPT (Multi-recipient + Streaming AEAD 64 KB)
// =========================================================================
fn cmd_encrypt(
    recipient_args: &[String],
    in_path: &str,
    out_path: &str,
) -> Result<(), Box<dyn Error>> {
    if recipient_args.is_empty() || recipient_args.len() > u16::MAX as usize {
        return Err("Can it nhat 1 khoa cong khai nguoi nhan".into());
    }

    // Bước 1: Sinh 1 file_key ngẫu nhiên 32 byte dùng chung cho nội dung tệp
    let mut file_key = [0u8; 32];
    OsRng.fill_bytes(&mut file_key);

    // Bước 2: Bọc (wrap) file_key cho từng người nhận bằng Ephemeral X25519 riêng biệt
    let mut stanzas: Vec<([u8; 32], Vec<u8>)> = Vec::with_capacity(recipient_args.len());
    let zero_nonce = [0u8; 12]; // An toàn vì mỗi stanza dùng 1 wrap_key hoàn toàn mới

    for rec_arg in recipient_args {
        let rec_pub_bytes = load_key_arg(rec_arg)?;
        let rec_pub = PublicKey::from(rec_pub_bytes);

        let eph_secret = EphemeralSecret::random_from_rng(OsRng);
        let eph_pub = PublicKey::from(&eph_secret);
        let shared = eph_secret.diffie_hellman(&rec_pub);

        let mut shared_bytes = *shared.as_bytes();
        let mut wrap_key = derive_wrap_key(&shared_bytes, eph_pub.as_bytes(), &rec_pub_bytes)?;
        shared_bytes.zeroize();

        let wrap_cipher = ChaCha20Poly1305::new_from_slice(&wrap_key)
            .map_err(|_| "Khoi tao wrap cipher that bai")?;
        wrap_key.zeroize();

        let wrapped = wrap_cipher
            .encrypt(Nonce::from_slice(&zero_nonce), file_key.as_ref())
            .map_err(|_| "Boc file_key that bai")?;

        stanzas.push((*eph_pub.as_bytes(), wrapped));
    }

    // Bước 3: Dẫn xuất payload_key từ file_key + salt 16 byte ngẫu nhiên
    let mut payload_salt = [0u8; 16];
    OsRng.fill_bytes(&mut payload_salt);
    let mut payload_key = derive_payload_key(&file_key, &payload_salt)?;
    file_key.zeroize();

    let payload_cipher = ChaCha20Poly1305::new_from_slice(&payload_key)
        .map_err(|_| "Khoi tao payload cipher that bai")?;
    payload_key.zeroize();

    // Bước 4: Ghi Header (MAGIC + danh sách Stanza + payload_salt)
    let mut reader = BufReader::new(File::open(in_path)?);
    let mut writer = BufWriter::new(File::create(out_path)?);

    writer.write_all(MAGIC_V2)?;
    writer.write_all(&(stanzas.len() as u16).to_be_bytes())?;
    for (eph_pub, wrapped) in &stanzas {
        writer.write_all(eph_pub)?; // 32B
        writer.write_all(wrapped)?; // 48B (32B file_key + 16B tag)
    }
    writer.write_all(&payload_salt)?;

    // Bước 5: Đọc & mã hóa từng khối 64 KB (Streaming)
    let mut buf = vec![0u8; CHUNK_SIZE];
    let mut chunk_index: u64 = 0;
    let mut total_plain: u64 = 0;

    loop {
        let mut read_len = 0;
        while read_len < CHUNK_SIZE {
            let n = reader.read(&mut buf[read_len..])?;
            if n == 0 {
                break;
            }
            read_len += n;
        }

        // Nếu đọc ít hơn CHUNK_SIZE thì đây chắc chắn là chunk cuối cùng
        let is_last = read_len < CHUNK_SIZE;
        let nonce = make_chunk_nonce(chunk_index, is_last);
        let ciphertext = payload_cipher
            .encrypt(Nonce::from_slice(&nonce), &buf[..read_len])
            .map_err(|_| "Ma hoa chunk that bai")?;

        writer.write_all(&(ciphertext.len() as u32).to_be_bytes())?;
        writer.write_all(&ciphertext)?;

        total_plain += read_len as u64;
        chunk_index += 1;

        if is_last {
            break;
        }
    }

    writer.flush()?;
    println!(
        "[ENCRYPT OK] {in_path} ({total_plain} B, {chunk_index} chunks) -> {out_path} ({} nguoi nhan)",
        stanzas.len()
    );
    Ok(())
}

// =========================================================================
// 3. DECRYPT (Tìm Stanza khớp khóa + Giải mã Streaming 64 KB)
// =========================================================================
fn cmd_decrypt(priv_key_arg: &str, in_path: &str, out_path: &str) -> Result<(), Box<dyn Error>> {
    let mut priv_bytes = load_key_arg(priv_key_arg)?;
    let recipient_secret = StaticSecret::from(priv_bytes);
    priv_bytes.zeroize();
    let recipient_pub = PublicKey::from(&recipient_secret);

    let mut reader = BufReader::new(File::open(in_path)?);

    // Đọc và kiểm tra MAGIC
    let mut magic = [0u8; 8];
    reader.read_exact(&mut magic)?;
    if &magic != MAGIC_V2 {
        return Err("Tep khong dung dinh dang MINIAGE2".into());
    }

    let mut count_bytes = [0u8; 2];
    reader.read_exact(&mut count_bytes)?;
    let num_recipients = u16::from_be_bytes(count_bytes) as usize;

    // Thử mở từng Stanza bằng Private Key của mình để lấy lại file_key
    let mut recovered_file_key: Option<[u8; 32]> = None;
    let zero_nonce = [0u8; 12];

    for _ in 0..num_recipients {
        let mut eph_pub_bytes = [0u8; 32];
        let mut wrapped = [0u8; 48];
        reader.read_exact(&mut eph_pub_bytes)?;
        reader.read_exact(&mut wrapped)?;

        if recovered_file_key.is_some() {
            continue; // Đã mở được rồi, chỉ đọc lướt qua các stanza còn lại
        }

        let eph_pub = PublicKey::from(eph_pub_bytes);
        let shared = recipient_secret.diffie_hellman(&eph_pub);
        let mut shared_bytes = *shared.as_bytes();
        let mut wrap_key =
            derive_wrap_key(&shared_bytes, &eph_pub_bytes, recipient_pub.as_bytes())?;
        shared_bytes.zeroize();

        let wrap_cipher = ChaCha20Poly1305::new_from_slice(&wrap_key)
            .map_err(|_| "Khoi tao wrap cipher that bai")?;
        wrap_key.zeroize();

        if let Ok(mut plain_key) = wrap_cipher.decrypt(Nonce::from_slice(&zero_nonce), &wrapped[..])
        {
            if plain_key.len() == 32 {
                let mut fk = [0u8; 32];
                fk.copy_from_slice(&plain_key);
                plain_key.zeroize();
                recovered_file_key = Some(fk);
            }
        }
    }

    let mut file_key = recovered_file_key
        .ok_or("GIAI MA THAT BAI! Khoa bi mat cua ban khong nam trong danh sach nguoi nhan.")?;

    let mut payload_salt = [0u8; 16];
    reader.read_exact(&mut payload_salt)?;
    let mut payload_key = derive_payload_key(&file_key, &payload_salt)?;
    file_key.zeroize();

    let payload_cipher = ChaCha20Poly1305::new_from_slice(&payload_key)
        .map_err(|_| "Khoi tao payload cipher that bai")?;
    payload_key.zeroize();

    // Giải mã từng chunk và ghi ra tệp đích
    let mut writer = BufWriter::new(File::create(out_path)?);
    let mut chunk_index: u64 = 0;
    let mut total_plain: u64 = 0;

    loop {
        let mut len_bytes = [0u8; 4];
        if let Err(e) = reader.read_exact(&mut len_bytes) {
            return Err(format!("Tep bi cat cut bat ngo (thieu chunk cuoi): {e}").into());
        }
        let cipher_len = u32::from_be_bytes(len_bytes) as usize;
        if cipher_len < 16 || cipher_len > CHUNK_SIZE + 16 {
            return Err(format!("Kich thuoc chunk khong hop le: {cipher_len} B").into());
        }

        let mut ciphertext = vec![0u8; cipher_len];
        reader.read_exact(&mut ciphertext)?;

        // Thử giải mã với is_last = false trước; nếu fail thì thử is_last = true
        let normal_nonce = make_chunk_nonce(chunk_index, false);
        let final_nonce = make_chunk_nonce(chunk_index, true);

        if let Ok(plain) = payload_cipher.decrypt(Nonce::from_slice(&normal_nonce), &ciphertext[..])
        {
            writer.write_all(&plain)?;
            total_plain += plain.len() as u64;
            chunk_index += 1;
        } else if let Ok(plain) =
            payload_cipher.decrypt(Nonce::from_slice(&final_nonce), &ciphertext[..])
        {
            writer.write_all(&plain)?;
            total_plain += plain.len() as u64;
            chunk_index += 1;

            // Đảm bảo không còn dữ liệu rác chèn thêm sau chunk cuối
            let mut extra = [0u8; 1];
            if reader.read(&mut extra)? != 0 {
                return Err("Phat hien du lieu thua sau chunk cuoi (nghi bi chen du lieu)!".into());
            }
            break;
        } else {
            return Err(format!(
                "GIAI MA THAT BAI tai chunk #{chunk_index}! Tep da bi chinh sua hoac trao chunk."
            )
            .into());
        }
    }

    writer.flush()?;
    println!(
        "[DECRYPT OK] {in_path} -> {out_path} ({total_plain} B, {chunk_index} chunks, toan ven AEAD hop le)"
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
            // Cú pháp: encrypt <in_file> <out_file> <pub1> [pub2 ...]
            if args.len() < 4 {
                return Err(
                    "Cach dung: cargo run -- encrypt <in_file> <out_file> <pub1> [pub2 ...]".into(),
                );
            }
            cmd_encrypt(&args[3..], &args[1], &args[2])?;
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
            println!("mini-age-vault v2 - Multi-recipient + Streaming AEAD 64KB");
            println!("Cach dung:");
            println!("  1) Sinh khoa : cargo run -- keygen [ten_file_prefix]");
            println!("  2) Ma hoa    : cargo run -- encrypt <in_file> <out.age> <alice.pub> [bob.pub ...]");
            println!("  3) Giai ma   : cargo run -- decrypt <alice.key> <in.age> <out_file>");
        }
    }
    Ok(())
}

// 2. Chạy và kiểm chứng Multi-recipient + Streaming
// # 1. Sinh thêm cặp khóa cho Bob (đã có Alice ở Bước 1)
// cargo run -- keygen bob

// # 2. Mã hóa 1 tệp cho CẢ Alice và Bob cùng đọc được
// cargo run -- encrypt secret.txt shared.age alice.pub bob.pub

// # 3. Cả Alice lẫn Bob đều giải mã được bằng khóa riêng của mình
// cargo run -- decrypt alice.key shared.age alice_out.txt
// cargo run -- decrypt bob.key shared.age bob_out.txt
// Get-Content bob_out.txt

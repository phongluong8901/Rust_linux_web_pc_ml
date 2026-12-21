// Sang Bước 2 (bước cuối của shamir-secret-splitter & khép lại Nhóm 1): nhúng SHA-256 integrity checksum (32 byte) vào bí mật trước khi tách và kiểm chứng bằng ConstantTimeEq khi ghép — lập tức phát hiện nếu truyền thiếu ngưỡng $k$ hoặc có mảnh bị sửa dù chỉ 1 bit, đồng thời bổ sung chế độ tách/ghép trực tiếp từ tệp (split-file / combine-file).

use rand::{rngs::OsRng, RngCore};
use sha2::{Digest, Sha256}; // [M] Tính checksum SHA-256 phát hiện mảnh giả hoặc thiếu ngưỡng k
use std::collections::HashSet;
use std::env;
use std::error::Error;
use std::fs; // [M] Đọc/ghi tệp bí mật và các tệp mảnh share
use subtle::ConstantTimeEq; // [M] So sánh 32 byte checksum theo thời gian hằng
use zeroize::Zeroize;

const CHECKSUM_LEN: usize = 32; // [M] 32 byte SHA-256 gắn ở cuối payload trước khi tách

// =========================================================================
// 1. BỘ PHÉP TOÁN TRƯỜNG HỮU HẠN GF(2^8)
// =========================================================================

#[inline]
fn gf_add(a: u8, b: u8) -> u8 {
    a ^ b
}

fn gf_mul(mut a: u8, mut b: u8) -> u8 {
    let mut p: u8 = 0;
    for _ in 0..8 {
        if (b & 1) != 0 {
            p ^= a;
        }
        let hi_bit = a & 0x80;
        a <<= 1;
        if hi_bit != 0 {
            a ^= 0x1b;
        }
        b >>= 1;
    }
    p
}

fn gf_pow(mut base: u8, mut exp: u8) -> u8 {
    let mut res: u8 = 1;
    while exp > 0 {
        if (exp & 1) != 0 {
            res = gf_mul(res, base);
        }
        base = gf_mul(base, base);
        exp >>= 1;
    }
    res
}

fn gf_inv(a: u8) -> u8 {
    assert_ne!(a, 0, "Khong the tinh nghich dao cua 0 trong GF(2^8)");
    gf_pow(a, 254)
}

#[inline]
fn gf_div(a: u8, b: u8) -> u8 {
    gf_mul(a, gf_inv(b))
}

fn eval_poly(coeffs: &[u8], x: u8) -> u8 {
    let mut acc: u8 = 0;
    for &c in coeffs.iter().rev() {
        acc = gf_add(gf_mul(acc, x), c);
    }
    acc
}

// =========================================================================
// 2. SHAMIR'S SECRET SHARING + SHA-256 INTEGRITY CHECKSUM
// =========================================================================

fn split_secret(secret: &[u8], k: u8, n: u8) -> Result<Vec<(u8, Vec<u8>)>, Box<dyn Error>> {
    if k < 2 || n < k {
        return Err("Dieu kien bat buoc: 2 <= k <= n <= 255".into());
    }
    if secret.is_empty() {
        return Err("Bi mat khong duoc de trong".into());
    }

    // [M] Đóng gói payload = [secret_bytes][SHA-256(secret_bytes): 32B]
    let checksum: [u8; CHECKSUM_LEN] = Sha256::digest(secret).into();
    let mut payload = Vec::with_capacity(secret.len() + CHECKSUM_LEN);
    payload.extend_from_slice(secret);
    payload.extend_from_slice(&checksum);

    let mut shares: Vec<(u8, Vec<u8>)> = (1..=n)
        .map(|x| (x, Vec::with_capacity(payload.len())))
        .collect();

    let mut coeffs = vec![0u8; k as usize];
    for &byte in &payload {
        coeffs[0] = byte;
        OsRng.fill_bytes(&mut coeffs[1..]);

        for (x, y_buf) in shares.iter_mut() {
            y_buf.push(eval_poly(&coeffs, *x));
        }
    }
    coeffs.zeroize();
    payload.zeroize();

    Ok(shares)
}

fn combine_shares(shares: &[(u8, Vec<u8>)]) -> Result<Vec<u8>, Box<dyn Error>> {
    if shares.len() < 2 {
        return Err("Can it nhat 2 manh share de khoi phuc".into());
    }

    let payload_len = shares[0].1.len();
    if payload_len <= CHECKSUM_LEN {
        return Err("Manh share qua ngan (thieu SHA-256 checksum)".into());
    }

    let mut seen_x = HashSet::new();
    for (x, y) in shares {
        if *x == 0 {
            return Err("Toa do x = 0 khong hop le".into());
        }
        if !seen_x.insert(*x) {
            return Err(format!("Trung lap manh share co toa do x = {x}").into());
        }
        if y.len() != payload_len {
            return Err("Cac manh share khong cung do dai".into());
        }
    }

    let mut basis = vec![0u8; shares.len()];
    for (i, (xi, _)) in shares.iter().enumerate() {
        let mut num: u8 = 1;
        let mut den: u8 = 1;
        for (j, (xj, _)) in shares.iter().enumerate() {
            if i != j {
                num = gf_mul(num, *xj);
                den = gf_mul(den, gf_add(*xi, *xj));
            }
        }
        basis[i] = gf_div(num, den);
    }

    let mut payload = vec![0u8; payload_len];
    for byte_idx in 0..payload_len {
        let mut val: u8 = 0;
        for (i, (_, y_buf)) in shares.iter().enumerate() {
            val = gf_add(val, gf_mul(y_buf[byte_idx], basis[i]));
        }
        payload[byte_idx] = val;
    }

    // [M] Tách bí mật và 32 byte checksum, kiểm chứng bằng ConstantTimeEq
    let split_at = payload_len - CHECKSUM_LEN;
    let secret_slice = &payload[..split_at];
    let embedded_hash = &payload[split_at..];
    let computed_hash: [u8; CHECKSUM_LEN] = Sha256::digest(secret_slice).into();

    let is_valid: bool = computed_hash.ct_eq(embedded_hash).into();
    if !is_valid {
        payload.zeroize();
        return Err(
            "CHECKSUM THAT BAI! Thieu so manh toi thieu (k) hoac co manh bi sua doi/hong.".into(),
        );
    }

    let secret = secret_slice.to_vec();
    payload.zeroize();
    Ok(secret)
}

fn parse_share_str(s: &str) -> Result<(u8, Vec<u8>), Box<dyn Error>> {
    let (x_str, y_str) = s
        .trim()
        .split_once(':')
        .ok_or_else(|| format!("Dinh dang manh khong hop le (can x:hex): '{s}'"))?;
    let x = u8::from_str_radix(x_str, 16)?;
    let y = hex::decode(y_str)?;
    Ok((x, y))
}

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = env::args().skip(1).collect();
    let cmd = args.first().map(String::as_str).unwrap_or("help");

    match cmd {
        "split" => {
            if args.len() < 4 {
                return Err("Cach dung: cargo run -- split <k> <n> \"<bi_mat>\"".into());
            }
            let k: u8 = args[1].parse()?;
            let n: u8 = args[2].parse()?;
            let mut secret = args[3].as_bytes().to_vec();

            let shares = split_secret(&secret, k, n)?;
            secret.zeroize();

            println!("[SPLIT OK] Da tach thanh {n} manh (k = {k}, kem SHA-256 checksum):\n");
            for (x, y) in shares {
                println!("  Share #{x:02}: {:02x}:{}", x, hex::encode(y));
            }
        }
        "combine" => {
            if args.len() < 3 {
                return Err(
                    "Cach dung: cargo run -- combine <share_1> <share_2> [share_3 ...]".into(),
                );
            }
            let mut shares = Vec::new();
            for raw in &args[1..] {
                shares.push(parse_share_str(raw)?);
            }

            let mut recovered = combine_shares(&shares)?;
            let text = String::from_utf8_lossy(&recovered).to_string();
            recovered.zeroize();

            println!(
                "[COMBINE OK] Checksum SHA-256 hop le ({} manh): {text}",
                shares.len()
            );
        }
        // [M] Tách 1 tệp bí mật (vd: private key, recovery seed) thành n tệp .share1 .. .shareN
        "split-file" => {
            if args.len() < 5 {
                return Err(
                    "Cach dung: cargo run -- split-file <k> <n> <input_file> <out_prefix>".into(),
                );
            }
            let k: u8 = args[1].parse()?;
            let n: u8 = args[2].parse()?;
            let in_path = &args[3];
            let prefix = &args[4];

            let mut secret = fs::read(in_path)?;
            let orig_len = secret.len();
            let shares = split_secret(&secret, k, n)?;
            secret.zeroize();

            for (x, y) in shares {
                let share_path = format!("{prefix}.share{x}");
                let line = format!("{x:02x}:{}\n", hex::encode(y));
                fs::write(&share_path, line)?;
                println!("  [SAVED] {share_path}");
            }
            println!("[SPLIT-FILE OK] Da tach '{in_path}' ({orig_len} B) thanh {n} tep (k = {k}).");
        }
        // [M] Khôi phục tệp gốc từ >= k tệp .share
        "combine-file" => {
            if args.len() < 4 {
                return Err(
                    "Cach dung: cargo run -- combine-file <output_file> <share_file_1> <share_file_2> ..."
                        .into(),
                );
            }
            let out_path = &args[1];
            let mut shares = Vec::new();
            for path in &args[2..] {
                let content = fs::read_to_string(path)?;
                shares.push(parse_share_str(&content)?);
            }

            let mut recovered = combine_shares(&shares)?;
            fs::write(out_path, &recovered)?;
            let out_len = recovered.len();
            recovered.zeroize();

            println!(
                "[COMBINE-FILE OK] Checksum SHA-256 hop le -> da ghi '{out_path}' ({out_len} B)."
            );
        }
        _ => {
            println!("shamir-secret-splitter v2 - GF(2^8) + SHA-256 Integrity Checksum");
            println!("Cach dung:");
            println!("  1) Tach chuoi : cargo run -- split <k> <n> \"<bi_mat>\"");
            println!("  2) Ghep chuoi : cargo run -- combine <share_1> <share_2> ...");
            println!("  3) Tach tep   : cargo run -- split-file <k> <n> <in_file> <out_prefix>");
            println!("  4) Ghep tep   : cargo run -- combine-file <out_file> <s1> <s2> ...");
        }
    }

    Ok(())
}

// 3. Chạy và kiểm chứng SHA-256 Checksum & File Mode
// # 1. Tạo file bí mật mẫu và tách thành 5 mảnh (ngưỡng k = 3)
// "SEED_PHRASE=witch collapse practice feed shame open despair creek road again ice least" | Out-File -Encoding utf8 seed.txt
// cargo run -- split-file 3 5 seed.txt backup

// # 2. Thử ghép chỉ 2 mảnh (< k = 3) -> phải báo lỗi CHECKSUM THAT BAI!
// cargo run -- combine-file restored.txt backup.share1 backup.share3

// # 3. Ghép đủ 3 mảnh bất kỳ -> khôi phục nguyên vẹn và kiểm chứng SHA-256 hợp lệ
// cargo run -- combine-file restored.txt backup.share1 backup.share3 backup.share5
// Get-Content restored.txt

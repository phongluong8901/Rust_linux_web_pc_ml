use rand::{rngs::OsRng, RngCore};
use std::collections::HashSet;
use std::env;
use std::error::Error;
use zeroize::Zeroize;

// =========================================================================
// 1. BỘ PHÉP TOÁN TRƯỜNG HỮU HẠN GF(2^8) (Đa thức tối giản AES: x^8 + x^4 + x^3 + x + 1 = 0x11b)
// =========================================================================

// Cộng và trừ trong GF(2^8) đều là phép XOR
#[inline]
fn gf_add(a: u8, b: u8) -> u8 {
    a ^ b
}

// Nhân 2 phần tử trong GF(2^8) bằng thuật toán Russian Peasant Multiplication
fn gf_mul(mut a: u8, mut b: u8) -> u8 {
    let mut p: u8 = 0;
    for _ in 0..8 {
        if (b & 1) != 0 {
            p ^= a;
        }
        let hi_bit = a & 0x80;
        a <<= 1;
        if hi_bit != 0 {
            a ^= 0x1b; // Rút gọn modulo x^8 + x^4 + x^3 + x + 1
        }
        b >>= 1;
    }
    p
}

// Lũy thừa a^exp trong GF(2^8)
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

// Nghịch đảo nhân trong GF(2^8): theo định lý Fermat nhỏ, a^(-1) = a^(2^8 - 2) = a^254
fn gf_inv(a: u8) -> u8 {
    assert_ne!(a, 0, "Khong the tinh nghich dao cua 0 trong GF(2^8)");
    gf_pow(a, 254)
}

#[inline]
fn gf_div(a: u8, b: u8) -> u8 {
    gf_mul(a, gf_inv(b))
}

// Tính giá trị đa thức f(x) = c[0] + c[1]*x + ... + c[k-1]*x^(k-1) theo sơ đồ Horner
fn eval_poly(coeffs: &[u8], x: u8) -> u8 {
    let mut acc: u8 = 0;
    for &c in coeffs.iter().rev() {
        acc = gf_add(gf_mul(acc, x), c);
    }
    acc
}

// =========================================================================
// 2. THUẬT TOÁN SHAMIR'S SECRET SHARING (SPLIT & COMBINE)
// =========================================================================

// Tách `secret` thành `n` mảnh, yêu cầu tối thiểu `k` mảnh để khôi phục (2 <= k <= n <= 255)
fn split_secret(secret: &[u8], k: u8, n: u8) -> Result<Vec<(u8, Vec<u8>)>, Box<dyn Error>> {
    if k < 2 || n < k {
        return Err("Dieu kien bat buoc: 2 <= k <= n <= 255".into());
    }
    if secret.is_empty() {
        return Err("Bi mat khong duoc de trong".into());
    }

    // Khởi tạo n mảnh với tọa độ x = 1..=n (tuyệt đối không dùng x = 0 vì f(0) chính là bí mật!)
    let mut shares: Vec<(u8, Vec<u8>)> = (1..=n)
        .map(|x| (x, Vec::with_capacity(secret.len())))
        .collect();

    // Với mỗi byte của bí mật, sinh 1 đa thức ngẫu nhiên bậc (k - 1) có hệ số tự do c[0] = byte bí mật
    let mut coeffs = vec![0u8; k as usize];
    for &byte in secret {
        coeffs[0] = byte;
        OsRng.fill_bytes(&mut coeffs[1..]); // Hệ số bậc cao sinh ngẫu nhiên mật mã từ OsRng

        for (x, y_buf) in shares.iter_mut() {
            y_buf.push(eval_poly(&coeffs, *x));
        }
    }
    coeffs.zeroize(); // Xóa sạch hệ số đa thức khỏi RAM

    Ok(shares)
}

// Khôi phục bí mật từ danh sách mảnh (x_i, y_i) bằng Nội suy Lagrange tại x = 0:
// f(0) = sum_i( y_i * prod_{j != i} (x_j / (x_i XOR x_j)) )
fn combine_shares(shares: &[(u8, Vec<u8>)]) -> Result<Vec<u8>, Box<dyn Error>> {
    if shares.len() < 2 {
        return Err("Can it nhat 2 manh share de khoi phuc".into());
    }

    let secret_len = shares[0].1.len();
    let mut seen_x = HashSet::new();
    for (x, y) in shares {
        if *x == 0 {
            return Err("Toa do x = 0 khong hop le".into());
        }
        if !seen_x.insert(*x) {
            return Err(format!("Trung lap manh share co toa do x = {x}").into());
        }
        if y.len() != secret_len {
            return Err("Cac manh share khong cung do dai".into());
        }
    }

    // Tính trước các trọng số cơ sở Lagrange L_i(0) một lần cho toàn bộ các byte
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

    // Nội suy từng byte của bí mật gốc
    let mut recovered = vec![0u8; secret_len];
    for byte_idx in 0..secret_len {
        let mut val: u8 = 0;
        for (i, (_, y_buf)) in shares.iter().enumerate() {
            val = gf_add(val, gf_mul(y_buf[byte_idx], basis[i]));
        }
        recovered[byte_idx] = val;
    }

    Ok(recovered)
}

// Parse định dạng chuỗi mảnh share: "<x_hex>:<y_bytes_hex>" (vd: "01:4f2a...")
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

            println!("[SPLIT OK] Da tach thanh {n} manh (nguong khoi phuc k = {k}):\n");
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
                "[COMBINE OK] Bi mat khoi phuc ({} manh): {text}",
                shares.len()
            );
        }
        _ => {
            println!("shamir-secret-splitter - Shamir's Secret Sharing (k-of-n) tren GF(2^8)");
            println!("Cach dung:");
            println!("  1) Tach bi mat      : cargo run -- split <k> <n> \"<bi_mat>\"");
            println!("  2) Khoi phuc bi mat : cargo run -- combine <share_1> <share_2> ...");
        }
    }

    Ok(())
}

// 4. Chạy và kiểm tra trên PowerShell
// # 1. Tách bí mật thành 5 mảnh, chỉ cần bất kỳ 3 mảnh là khôi phục được (3-of-5)
// cargo run -- split 3 5 "MASTER-KEY-2026-RUST-SEC"

// # 2. Copy bất kỳ 3 mảnh (vd: Share #01, Share #03, Share #05) để khôi phục lại:
// cargo run -- combine "01:<hex_1>" "03:<hex_3>" "05:<hex_5>"

// # 3. Thử chỉ đưa 2 mảnh (< k=3) -> ra dữ liệu rác hoàn toàn, không lộ chút thông tin nào!
// cargo run -- combine "01:<hex_1>" "03:<hex_3>"

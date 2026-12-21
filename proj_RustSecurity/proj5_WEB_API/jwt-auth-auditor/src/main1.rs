use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use hmac::{Hmac, Mac};
use jsonwebtoken::{encode, Algorithm, EncodingKey, Header};
use serde::Serialize;
use serde_json::{json, Value};
use sha2::Sha256;
use std::collections::HashMap;
use std::env;
use std::error::Error;
use std::time::{SystemTime, UNIX_EPOCH};

type HmacSha256 = Hmac<Sha256>;

// Danh sách các khóa bí mật mặc định hay bị bỏ quên từ môi trường dev/tutorial
const COMMON_DEV_SECRETS: &[&str] = &[
    "secret",
    "secret123",
    "changeme",
    "password",
    "123456",
    "jwt_secret",
    "supersecret",
    "my-secret-key",
    "default",
    "test",
];

// Danh sách tên trường nhạy cảm không bao giờ nên để plaintext trong JWT payload
const SENSITIVE_CLAIM_KEYS: &[&str] = &[
    "password",
    "passwd",
    "pwd",
    "secret",
    "api_key",
    "apikey",
    "private_key",
    "credit_card",
    "ssn",
];

#[derive(Debug, Serialize)]
struct Finding {
    severity: &'static str,
    code: &'static str,
    message: String,
    remediation: &'static str,
}

fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

// Tính Shannon Entropy để đánh giá độ ngẫu nhiên của secret key cấu hình
fn shannon_entropy(data: &[u8]) -> f64 {
    if data.is_empty() {
        return 0.0;
    }
    let mut counts: HashMap<u8, usize> = HashMap::new();
    for &b in data {
        *counts.entry(b).or_insert(0) += 1;
    }
    let len = data.len() as f64;
    counts.values().fold(0.0, |acc, &c| {
        let p = c as f64 / len;
        acc - p * p.log2()
    })
}

// =========================================================================
// 1. KIỂM TOÁN CẤU TRÚC & CHÍNH SÁCH CỦA 1 CHUỖI JWT
// =========================================================================
fn audit_jwt(token: &str, verify_secret: Option<&str>) -> Result<(), Box<dyn Error>> {
    let parts: Vec<&str> = token.trim().split('.').collect();
    if parts.len() != 3 {
        return Err("Chuoi JWT khong hop le (phai gom 3 phan: header.payload.signature)".into());
    }

    let header_bytes = URL_SAFE_NO_PAD
        .decode(parts[0])
        .map_err(|e| format!("Loi giai ma Base64URL Header: {e}"))?;
    let payload_bytes = URL_SAFE_NO_PAD
        .decode(parts[1])
        .map_err(|e| format!("Loi giai ma Base64URL Payload: {e}"))?;

    let header: Value = serde_json::from_slice(&header_bytes)?;
    let payload: Value = serde_json::from_slice(&payload_bytes)?;

    let mut findings: Vec<Finding> = Vec::new();

    // --- A. Kiểm toán Header ---
    let alg = header["alg"].as_str().unwrap_or("");
    if alg.is_empty() {
        findings.push(Finding {
            severity: "HIGH",
            code: "JWT-HDR-001",
            message: "Thieu truong 'alg' trong JWT Header".into(),
            remediation: "Bat buoc chi dinh thuat toan ky tuong minh (vd: HS256, EdDSA, RS256).",
        });
    } else if alg.eq_ignore_ascii_case("none") {
        findings.push(Finding {
            severity: "CRITICAL",
            code: "JWT-HDR-002",
            message: format!("Phat hien alg='{alg}' (khong ky xac thuc)!"),
            remediation: "Tu choi tuyet doi alg=none o server; chi dinh allowlist thuat toan co dinh trong Validation.",
        });
    }

    if parts[2].is_empty() {
        findings.push(Finding {
            severity: "CRITICAL",
            code: "JWT-SIG-001",
            message: "Phan chu ky (signature) bi de trong!".into(),
            remediation: "Luon yeu cau xac minh chu ky mat ma truoc khi tin tuong claims.",
        });
    }

    // Kiểm tra tham số 'kid' (Key ID) nếu có -> cảnh báo ký tự nguy hiểm
    if let Some(kid) = header["kid"].as_str() {
        if kid.contains("..") || kid.contains('/') || kid.contains('\\') || kid.contains('\'') {
            findings.push(Finding {
                severity: "HIGH",
                code: "JWT-HDR-003",
                message: format!("Truong 'kid' chua ky tu nghi ngo injection/traversal: '{kid}'"),
                remediation:
                    "Chi chap nhan 'kid' dang UUID/alphanumeric va tra cuu trong Map/JWKS co dinh.",
            });
        }
    }

    // --- B. Kiểm toán Claims (Payload) ---
    let now = now_unix_secs();

    match payload["exp"].as_i64() {
        None => findings.push(Finding {
            severity: "HIGH",
            code: "JWT-CLM-001",
            message: "Thieu truong 'exp' (thoi diem het han) -> token co gia tri vinh vien!".into(),
            remediation: "Luon gan 'exp' ngan han (vd: 15 phut - 1 gio) cho access token.",
        }),
        Some(exp) => {
            if exp < now {
                findings.push(Finding {
                    severity: "INFO",
                    code: "JWT-CLM-002",
                    message: format!("Token da het han (exp={exp} < now={now})."),
                    remediation:
                        "Dam bao server tu choi token het han va kiem tra clock skew hop ly.",
                });
            }
            if let Some(iat) = payload["iat"].as_i64() {
                let ttl = exp - iat;
                if ttl > 86_400 {
                    findings.push(Finding {
                        severity: "MEDIUM",
                        code: "JWT-CLM-003",
                        message: format!(
                            "Thoi han song cua token qua dai (TTL = {} gio).",
                            ttl / 3600
                        ),
                        remediation:
                            "Giam TTL access token xuong <= 1 gio va dung Refresh Token rieng.",
                    });
                }
            }
        }
    }

    for (claim, code) in [
        ("iss", "JWT-CLM-004"),
        ("aud", "JWT-CLM-005"),
        ("sub", "JWT-CLM-006"),
    ] {
        if payload.get(claim).is_none() {
            findings.push(Finding {
                severity: "LOW",
                code,
                message: format!("Thieu claim chuan '{claim}'."),
                remediation: "Bo sung va xac minh 'iss', 'aud', 'sub' de tranh dung nham token giua cac dich vu.",
            });
        }
    }

    // Kiểm tra lộ dữ liệu nhạy cảm dạng plaintext trong Payload
    if let Some(obj) = payload.as_object() {
        for key in obj.keys() {
            let lower = key.to_ascii_lowercase();
            if SENSITIVE_CLAIM_KEYS.iter().any(|s| lower.contains(s)) {
                findings.push(Finding {
                    severity: "HIGH",
                    code: "JWT-CLM-007",
                    message: format!(
                        "Phat hien truong nhay cam '{key}' luu plaintext trong JWT Payload!"
                    ),
                    remediation: "JWT mac dinh chi ma hoa Base64URL (ai cung doc duoc), khong luu mat khau/secret trong payload.",
                });
            }
        }
    }

    // --- C. Nếu người dùng cung cấp secret cấu hình của chính mình -> xác minh HS256 ---
    if let Some(secret) = verify_secret {
        if alg == "HS256" {
            let signing_input = format!("{}.{}", parts[0], parts[1]);
            let mut mac = HmacSha256::new_from_slice(secret.as_bytes())?;
            mac.update(signing_input.as_bytes());
            let sig_bytes = URL_SAFE_NO_PAD.decode(parts[2]).unwrap_or_default();

            if mac.verify_slice(&sig_bytes).is_ok() {
                println!("[VERIFY OK] Chu ky HS256 khop voi secret duoc cung cap.");
                audit_secret_strength(secret, &mut findings);
            } else {
                println!("[VERIFY FAIL] Chu ky HS256 KHONG khop voi secret duoc cung cap.");
            }
        }
    }

    // --- In báo cáo ---
    println!("================ JWT SECURITY AUDIT ================");
    println!("Header  : {}", serde_json::to_string(&header)?);
    println!("Payload : {}", serde_json::to_string(&payload)?);
    println!("----------------------------------------------------");
    if findings.is_empty() {
        println!("[PASS] Khong phat hien van de bao mat nao trong JWT.");
    } else {
        for f in &findings {
            println!("  [{}][{}] {}", f.severity, f.code, f.message);
            println!("     -> Fix: {}", f.remediation);
        }
        println!(
            "\n[TONG KET] Phat hien {} van de can khac phuc.",
            findings.len()
        );
    }
    println!("====================================================\n");
    Ok(())
}

// =========================================================================
// 2. KIỂM TOÁN ĐỘ MẠNH CỦA SECRET KEY CẤU HÌNH SERVER
// =========================================================================
fn audit_secret_strength(secret: &str, findings: &mut Vec<Finding>) {
    if secret.len() < 32 {
        findings.push(Finding {
            severity: "HIGH",
            code: "JWT-KEY-001",
            message: format!(
                "Secret key qua ngan ({} bytes < 32 bytes toi thieu cho HS256).",
                secret.len()
            ),
            remediation: "Sinh secret ngau nhien >= 32 bytes (256-bit) bang CSPRNG (vd: openssl rand -hex 32).",
        });
    }

    if COMMON_DEV_SECRETS
        .iter()
        .any(|s| s.eq_ignore_ascii_case(secret.trim()))
    {
        findings.push(Finding {
            severity: "CRITICAL",
            code: "JWT-KEY-002",
            message: "Secret key trung voi gia tri mac dinh/pho bien trong moi truong dev!".into(),
            remediation: "Thay ngay bang khoa ngau nhien manh va quan ly qua bien moi truong / Secret Manager.",
        });
    }

    let entropy = shannon_entropy(secret.as_bytes());
    if entropy < 3.5 {
        findings.push(Finding {
            severity: "MEDIUM",
            code: "JWT-KEY-003",
            message: format!(
                "Do hon loan (Shannon Entropy) cua secret thap: {entropy:.2} bit/ky tu."
            ),
            remediation: "Dung chuoi ngau nhien tu bo sinh so an toan thay vi chuoi de doan.",
        });
    }
}

// =========================================================================
// 3. CHẾ ĐỘ DEMO: TẠO MẪU JWT CẤU HÌNH YẾU VS CẤU HÌNH CHUẨN ĐỂ KIỂM CHỨNG
// =========================================================================
fn cmd_demo() -> Result<(), Box<dyn Error>> {
    let now = now_unix_secs();

    // Mẫu 1: JWT cấu hình yếu (thiếu exp/iss/aud, lộ password, dùng secret mặc định "secret123")
    let weak_claims = json!({
        "user": "alice",
        "role": "admin",
        "password": "my_plaintext_password"
    });
    let weak_secret = "secret123";
    let weak_token = encode(
        &Header::new(Algorithm::HS256),
        &weak_claims,
        &EncodingKey::from_secret(weak_secret.as_bytes()),
    )?;

    println!(">>> DEMO 1: Kiem toan JWT cau hinh yeu:");
    audit_jwt(&weak_token, Some(weak_secret))?;

    // Mẫu 2: JWT cấu hình chuẩn (đủ iss/aud/sub/iat/exp 15 phút, secret 32+ byte ngẫu nhiên)
    let strong_claims = json!({
        "iss": "auth.lab.local",
        "aud": "api.lab.local",
        "sub": "user-1024",
        "iat": now,
        "exp": now + 900
    });
    let strong_secret = "9f8c2e7b1d40593a8e2f7c1b4d6a9e3f5b2c8d0a1e4f7a9c";
    let strong_token = encode(
        &Header::new(Algorithm::HS256),
        &strong_claims,
        &EncodingKey::from_secret(strong_secret.as_bytes()),
    )?;

    println!(">>> DEMO 2: Kiem toan JWT cau hinh chuan:");
    audit_jwt(&strong_token, Some(strong_secret))?;
    Ok(())
}

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = env::args().skip(1).collect();
    let cmd = args.first().map(String::as_str).unwrap_or("demo");

    match cmd {
        "demo" => cmd_demo()?,
        "audit" => {
            let token = args
                .get(1)
                .ok_or("Cach dung: cargo run -- audit <jwt_token> [secret_de_kiem_tra]")?;
            let secret = args.get(2).map(String::as_str);
            audit_jwt(token, secret)?;
        }
        "audit-secret" => {
            let secret = args
                .get(1)
                .ok_or("Cach dung: cargo run -- audit-secret <secret_key>")?;
            let mut findings = Vec::new();
            audit_secret_strength(secret, &mut findings);
            if findings.is_empty() {
                println!("[SECRET OK] Secret key dat chuan do dai va entropy.");
            } else {
                for f in findings {
                    println!("  [{}][{}] {}", f.severity, f.code, f.message);
                    println!("     -> Fix: {}", f.remediation);
                }
            }
        }
        _ => {
            println!("jwt-auth-auditor - Cong cu kiem toan cau hinh JWT & Secret Key");
            println!("Cach dung:");
            println!("  1) Chay demo       : cargo run -- demo");
            println!("  2) Kiem toan JWT   : cargo run -- audit <jwt_token> [secret]");
            println!("  3) Kiem tra secret : cargo run -- audit-secret <secret_key>");
        }
    }
    Ok(())
}

// 4. Chạy và kiểm chứng trên PowerShell
// # 1. Chạy demo so sánh JWT cấu hình yếu vs JWT cấu hình chuẩn
// cargo run -- demo

// # 2. Kiểm tra độ mạnh 1 secret key cấu hình
// cargo run -- audit-secret "secret123"
// cargo run -- audit-secret "9f8c2e7b1d40593a8e2f7c1b4d6a9e3f5b2c8d0a1e4f7a9c"

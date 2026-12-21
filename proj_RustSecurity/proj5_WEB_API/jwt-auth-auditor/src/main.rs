// Sang Bước 2 (bước cuối của jwt-auth-auditor): bổ sung lệnh audit-jwks dùng reqwest + tokio để kiểm toán JWKS endpoint (/.well-known/jwks.json) và cờ --json để xuất báo cáo có cấu trúc tích hợp vào CI/CD:

// Kiểm toán JWKS Endpoint:
// Cảnh báo nếu endpoint dùng HTTP không mã hóa (trừ localhost/127.0.0.1).
// Phát hiện lộ khóa đối xứng (kty: "oct") trong JWKS công khai (CRITICAL).
// Kiểm tra từng khóa JWK có đủ kid, use: "sig", không dùng alg: "none", và kiểm tra độ dài khóa RSA (cảnh báo nếu < 2048 bit).
// Xuất báo cáo JSON (--json): Áp dụng cho cả audit lẫn audit-jwks.

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use hmac::{Hmac, Mac};
use jsonwebtoken::{encode, Algorithm, EncodingKey, Header};
use serde::Serialize;
use serde_json::{json, Value};
use sha2::Sha256;
use std::collections::{HashMap, HashSet};
use std::env;
use std::error::Error;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

type HmacSha256 = Hmac<Sha256>;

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

#[derive(Debug, Serialize)]
struct JwtAuditReport {
    header: Value,
    payload: Value,
    signature_verified: Option<bool>,
    findings: Vec<Finding>,
}

#[derive(Debug, Serialize)]
struct JwksAuditReport {
    url: String,
    total_keys: usize,
    findings: Vec<Finding>,
}

fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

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
fn audit_jwt(
    token: &str,
    verify_secret: Option<&str>,
    json_mode: bool,
) -> Result<(), Box<dyn Error>> {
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
            remediation: "Tu choi tuyet doi alg=none o server; chi dinh allowlist thuat toan co dinh.",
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

    if let Some(kid) = header["kid"].as_str() {
        if kid.contains("..") || kid.contains('/') || kid.contains('\\') || kid.contains('\'') {
            findings.push(Finding {
                severity: "HIGH",
                code: "JWT-HDR-003",
                message: format!("Truong 'kid' chua ky tu nghi ngo injection/traversal: '{kid}'"),
                remediation: "Chi chap nhan 'kid' dang UUID/alphanumeric va tra cuu trong Map/JWKS co dinh.",
            });
        }
    }

    // --- B. Kiểm toán Claims ---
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
                    remediation: "Dam bao server tu choi token het han va kiem tra clock skew hop ly.",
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
                        remediation: "Giam TTL access token xuong <= 1 gio va dung Refresh Token rieng.",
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
                    remediation: "JWT chi ma hoa Base64URL, khong luu mat khau/secret trong payload.",
                });
            }
        }
    }

    // --- C. Xác minh HS256 & kiểm tra độ mạnh secret nếu được cung cấp ---
    let mut sig_verified = None;
    if let Some(secret) = verify_secret {
        if alg == "HS256" {
            let signing_input = format!("{}.{}", parts[0], parts[1]);
            let mut mac = HmacSha256::new_from_slice(secret.as_bytes())?;
            mac.update(signing_input.as_bytes());
            let sig_bytes = URL_SAFE_NO_PAD.decode(parts[2]).unwrap_or_default();

            let ok = mac.verify_slice(&sig_bytes).is_ok();
            sig_verified = Some(ok);
            if ok {
                audit_secret_strength(secret, &mut findings);
            }
        }
    }

    if json_mode {
        let report = JwtAuditReport {
            header,
            payload,
            signature_verified: sig_verified,
            findings,
        };
        println!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(());
    }

    println!("================ JWT SECURITY AUDIT ================");
    println!("Header  : {}", serde_json::to_string(&header)?);
    println!("Payload : {}", serde_json::to_string(&payload)?);
    if let Some(ok) = sig_verified {
        println!("HS256   : {}", if ok { "VERIFIED OK" } else { "VERIFY FAILED" });
    }
    println!("----------------------------------------------------");
    if findings.is_empty() {
        println!("[PASS] Khong phat hien van de bao mat nao trong JWT.");
    } else {
        for f in &findings {
            println!("  [{}][{}] {}", f.severity, f.code, f.message);
            println!("     -> Fix: {}", f.remediation);
        }
        println!("\n[TONG KET] Phat hien {} van de can khac phuc.", findings.len());
    }
    println!("====================================================\n");
    Ok(())
}

// =========================================================================
// 2. [M] KIỂM TOÁN JWKS ENDPOINT (/.well-known/jwks.json) QUA REQWEST
// =========================================================================
async fn audit_jwks(url: &str, json_mode: bool) -> Result<(), Box<dyn Error>> {
    let mut findings: Vec<Finding> = Vec::new();

    // Kiểm tra giao thức truyền tải JWKS (bắt buộc HTTPS ngoài môi trường localhost)
    let is_local = url.starts_with("http://localhost") || url.starts_with("http://127.0.0.1");
    if url.starts_with("http://") && !is_local {
        findings.push(Finding {
            severity: "HIGH",
            code: "JWKS-TLS-001",
            message: "JWKS endpoint dang chay qua HTTP khong ma hoa!".into(),
            remediation: "Bat buoc phuc vu JWKS qua HTTPS de chong MITM thay doi khoa cong khai.",
        });
    }

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .user_agent("RustSec-JWT-Auditor/0.2")
        .build()?;

    let resp = client.get(url).send().await?;
    if !resp.status().is_success() {
        return Err(format!("JWKS endpoint tra ve HTTP {}", resp.status()).into());
    }

    let doc: Value = resp.json().await?;
    let keys = doc["keys"]
        .as_array()
        .ok_or("Phan hoi JWKS thieu mang 'keys' hop le")?;

    if keys.is_empty() {
        findings.push(Finding {
            severity: "HIGH",
            code: "JWKS-KEY-001",
            message: "Mang 'keys' trong JWKS dang rong.".into(),
            remediation: "Dam bao Auth Server cong bo it nhat 1 khoa cong khai dang hoat dong.",
        });
    }

    let mut seen_kids = HashSet::new();
    for (idx, k) in keys.iter().enumerate() {
        let kty = k["kty"].as_str().unwrap_or("");
        let kid = k["kid"].as_str().unwrap_or("");
        let alg = k["alg"].as_str().unwrap_or("");
        let key_use = k["use"].as_str().unwrap_or("");

        // 1. Lộ khóa đối xứng (oct) trong JWKS công khai
        if kty.eq_ignore_ascii_case("oct") {
            findings.push(Finding {
                severity: "CRITICAL",
                code: "JWKS-KEY-002",
                message: format!("Khoa #{idx} (kid='{kid}') co kty='oct' (khoa doi xung) bi lo cong khai!"),
                remediation: "Khong bao gio cong bo khoa doi xung (HMAC) trong JWKS; chi dung RSA/EC/OKP.",
            });
        }

        // 2. Kiểm tra thiếu hoặc trùng lặp kid
        if kid.is_empty() {
            findings.push(Finding {
                severity: "MEDIUM",
                code: "JWKS-KEY-003",
                message: format!("Khoa #{idx} thieu truong 'kid' (Key ID)."),
                remediation: "Gan 'kid' duy nhat cho moi khoa de ho tro xoay vong khoa (key rotation) an toan.",
            });
        } else if !seen_kids.insert(kid.to_string()) {
            findings.push(Finding {
                severity: "HIGH",
                code: "JWKS-KEY-004",
                message: format!("Trung lap 'kid' trong JWKS: '{kid}'."),
                remediation: "Dam bao moi khoa trong JWKS co 'kid' duy nhat.",
            });
        }

        // 3. Kiểm tra alg & use
        if alg.eq_ignore_ascii_case("none") {
            findings.push(Finding {
                severity: "CRITICAL",
                code: "JWKS-KEY-005",
                message: format!("Khoa #{idx} (kid='{kid}') khai bao alg='none'!"),
                remediation: "Loai bo khoa nay va chi dung thuat toan ky bat doi xung manh (RS256/ES256/EdDSA).",
            });
        }
        if key_use.is_empty() {
            findings.push(Finding {
                severity: "LOW",
                code: "JWKS-KEY-006",
                message: format!("Khoa #{idx} (kid='{kid}') thieu truong 'use' (vd: 'sig')."),
                remediation: "Khai bao ro \"use\": \"sig\" de phan biet khoa ky voi khoa ma hoa.",
            });
        }

        // 4. Kiểm tra độ dài khóa RSA (modulus 'n' tối thiểu 2048 bit = 256 byte)
        if kty.eq_ignore_ascii_case("RSA") {
            if let Some(n_b64) = k["n"].as_str() {
                if let Ok(n_bytes) = URL_SAFE_NO_PAD.decode(n_b64) {
                    let bits = n_bytes.len() * 8;
                    if bits < 2048 {
                        findings.push(Finding {
                            severity: "HIGH",
                            code: "JWKS-RSA-001",
                            message: format!(
                                "Khoa RSA #{idx} (kid='{kid}') co do dai yeu (~{bits} bit < 2048 bit)."
                            ),
                            remediation: "Nang cap khoa RSA len toi thieu 2048 bit hoac chuyen sang ECDSA/Ed25519.",
                        });
                    }
                }
            }
        }
    }

    if json_mode {
        let report = JwksAuditReport {
            url: url.to_string(),
            total_keys: keys.len(),
            findings,
        };
        println!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(());
    }

    println!("================ JWKS ENDPOINT AUDIT ================");
    println!("URL        : {url}");
    println!("Total Keys : {}", keys.len());
    println!("-----------------------------------------------------");
    if findings.is_empty() {
        println!("[PASS] Cau hinh JWKS dat chuan an toan.");
    } else {
        for f in &findings {
            println!("  [{}][{}] {}", f.severity, f.code, f.message);
            println!("     -> Fix: {}", f.remediation);
        }
        println!("\n[TONG KET] Phat hien {} van de.", findings.len());
    }
    println!("=====================================================\n");
    Ok(())
}

fn audit_secret_strength(secret: &str, findings: &mut Vec<Finding>) {
    if secret.len() < 32 {
        findings.push(Finding {
            severity: "HIGH",
            code: "JWT-KEY-001",
            message: format!(
                "Secret key qua ngan ({} bytes < 32 bytes toi thieu cho HS256).",
                secret.len()
            ),
            remediation: "Sinh secret ngau nhien >= 32 bytes (256-bit) bang CSPRNG.",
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
            remediation: "Thay ngay bang khoa ngau nhien manh va quan ly qua Secret Manager.",
        });
    }

    let entropy = shannon_entropy(secret.as_bytes());
    if entropy < 3.5 {
        findings.push(Finding {
            severity: "MEDIUM",
            code: "JWT-KEY-003",
            message: format!("Do hon loan (Shannon Entropy) cua secret thap: {entropy:.2} bit/ky tu."),
            remediation: "Dung chuoi ngau nhien tu bo sinh so an toan thay vi chuoi de doan.",
        });
    }
}

fn cmd_demo(json_mode: bool) -> Result<(), Box<dyn Error>> {
    let now = now_unix_secs();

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

    if !json_mode {
        println!(">>> DEMO 1: Kiem toan JWT cau hinh yeu:");
    }
    audit_jwt(&weak_token, Some(weak_secret), json_mode)?;

    if !json_mode {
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
        audit_jwt(&strong_token, Some(strong_secret), false)?;
    }
    Ok(())
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let raw_args: Vec<String> = env::args().skip(1).collect();
    let json_mode = raw_args.iter().any(|a| a == "--json");
    let args: Vec<String> = raw_args.into_iter().filter(|a| a != "--json").collect();
    let cmd = args.first().map(String::as_str).unwrap_or("demo");

    match cmd {
        "demo" => cmd_demo(json_mode)?,
        "audit" => {
            let token = args
                .get(1)
                .ok_or("Cach dung: cargo run -- audit <jwt_token> [secret] [--json]")?;
            let secret = args.get(2).map(String::as_str);
            audit_jwt(token, secret, json_mode)?;
        }
        "audit-jwks" => {
            let url = args
                .get(1)
                .ok_or("Cach dung: cargo run -- audit-jwks <jwks_url> [--json]")?;
            audit_jwks(url, json_mode).await?;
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
            println!("jwt-auth-auditor v2 - Kiem toan JWT, Secret Key & JWKS Endpoint");
            println!("Cach dung:");
            println!("  1) Chay demo       : cargo run -- demo [--json]");
            println!("  2) Kiem toan JWT   : cargo run -- audit <jwt_token> [secret] [--json]");
            println!("  3) Kiem toan JWKS  : cargo run -- audit-jwks <jwks_url> [--json]");
            println!("  4) Kiem tra secret : cargo run -- audit-secret <secret_key>");
        }
    }
    Ok(())
}

// 3. Chạy và kiểm chứng trên PowerShell
// # 1. Xuất báo cáo JSON cho chế độ demo
// cargo run -- demo --json

// # 2. Kiểm toán JWKS endpoint thực tế (ví dụ: Google OAuth2 public JWKS)
// cargo run -- audit-jwks https://www.googleapis.com/oauth2/v3/certs

// # 3. Xuất báo cáo JWKS dạng JSON
// cargo run -- audit-jwks https://www.googleapis.com/oauth2/v3/certs --json
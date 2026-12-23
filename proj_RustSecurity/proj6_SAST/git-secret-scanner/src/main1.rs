use aho_corasick::AhoCorasick;
use rayon::prelude::*;
use regex::Regex;
use std::collections::HashMap;
use std::env;
use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use walkdir::{DirEntry, WalkDir};

// Giới hạn kích thước tệp tối đa được quét (2 MB) để tránh đọc nhầm file dữ liệu lớn
const MAX_FILE_SIZE: u64 = 2 * 1024 * 1024;

// Thư mục mặc định bỏ qua khi quét mã nguồn
const IGNORED_DIRS: &[&str] = &[
    ".git",
    "target",
    "node_modules",
    ".venv",
    "dist",
    "build",
    ".idea",
    ".vscode",
];

// Danh sách từ khóa lọc nhanh tầng 1 (Aho-Corasick) -> dòng không chứa từ nào sẽ bỏ qua Regex
const PREFILTER_KEYWORDS: &[&str] = &[
    "AKIA",
    "ghp_",
    "gho_",
    "BEGIN",
    "PRIVATE KEY",
    "sk_live_",
    "xoxb-",
    "AIza",
    "api_key",
    "apikey",
    "secret",
    "password",
    "token",
];

struct SecretRule {
    id: &'static str,
    name: &'static str,
    regex: Regex,
    min_entropy: f64, // Ngưỡng Shannon Entropy tối thiểu (0.0 nếu là chữ ký cố định như PEM header)
}

#[derive(Debug)]
struct Finding {
    file: String,
    line_num: usize,
    rule_id: &'static str,
    rule_name: &'static str,
    entropy: f64,
    masked_match: String,
}

// =========================================================================
// 1. TÍNH SHANNON ENTROPY & CHE MỘT PHẦN SECRET KHI IN RA CONSOLE
// =========================================================================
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

// Che bớt phần giữa của secret để không làm lộ thêm trong log CI/CD
fn mask_secret(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    if chars.len() <= 10 {
        return "***".to_string();
    }
    let head: String = chars[..4].iter().collect();
    let tail: String = chars[chars.len() - 4..].iter().collect();
    format!("{head}****{tail}")
}

// Kiểm tra tệp nhị phân (chứa byte NUL 0x00 trong 1024 byte đầu tiên)
fn is_binary(bytes: &[u8]) -> bool {
    let sample_len = bytes.len().min(1024);
    bytes[..sample_len].contains(&0)
}

fn is_ignored_dir(entry: &DirEntry) -> bool {
    if !entry.file_type().is_dir() {
        return false;
    }
    entry
        .file_name()
        .to_str()
        .map(|name| IGNORED_DIRS.contains(&name))
        .unwrap_or(false)
}

// =========================================================================
// 2. XÂY DỰNG TẬP LUẬT PHÁT HIỆN SECRET
// =========================================================================
fn build_rules() -> Result<Vec<SecretRule>, Box<dyn Error>> {
    let defs = [
        (
            "SEC-AWS-01",
            "AWS Access Key ID",
            r"\b(AKIA[0-9A-Z]{16})\b",
            3.0,
        ),
        (
            "SEC-GH-01",
            "GitHub Personal Access Token",
            r"\b(gh[po]_[A-Za-z0-9]{36})\b",
            3.5,
        ),
        (
            "SEC-PRIVKEY-01",
            "Private Key (PEM)",
            r"(-----BEGIN (?:RSA |EC |OPENSSH |DSA )?PRIVATE KEY-----)",
            0.0,
        ),
        (
            "SEC-STRIPE-01",
            "Stripe Live Secret Key",
            r"\b(sk_live_[0-9a-zA-Z]{24,})\b",
            3.5,
        ),
        (
            "SEC-GCP-01",
            "Google API Key",
            r"\b(AIza[0-9A-Za-z\-_]{35})\b",
            3.5,
        ),
        (
            "SEC-GENERIC-01",
            "High-Entropy Generic Secret",
            r#"(?i)(?:api_key|apikey|secret|password|token)\s*[:=]\s*["']([A-Za-z0-9_\-/+=]{16,})["']"#,
            3.8, // Yêu cầu entropy >= 3.8 để bỏ qua chuỗi mẫu như "your_api_key_here"
        ),
    ];

    let mut rules = Vec::with_capacity(defs.len());
    for (id, name, pat, min_entropy) in defs {
        rules.push(SecretRule {
            id,
            name,
            regex: Regex::new(pat)?,
            min_entropy,
        });
    }
    Ok(rules)
}

// =========================================================================
// 3. QUÉT 1 TỆP ĐƠN LẺ (CHẠY SONG SONG TRÊN CÁC LUỒNG RAYON)
// =========================================================================
fn scan_file(path: &Path, ac: &AhoCorasick, rules: &[SecretRule]) -> Vec<Finding> {
    let mut findings = Vec::new();

    let Ok(meta) = fs::metadata(path) else {
        return findings;
    };
    if meta.len() == 0 || meta.len() > MAX_FILE_SIZE {
        return findings;
    }

    let Ok(bytes) = fs::read(path) else {
        return findings;
    };
    if is_binary(&bytes) {
        return findings;
    }

    let content = String::from_utf8_lossy(&bytes);
    let file_str = path.to_string_lossy().replace('\\', "/");

    for (idx, line) in content.lines().enumerate() {
        // Bỏ qua dòng có chú thích loại trừ chủ động (inline allowlist)
        if line.contains("secret-scanner:ignore") {
            continue;
        }
        // Tầng 1: Lọc nhanh bằng Aho-Corasick -> không khớp từ khóa nào thì bỏ qua ngay
        if !ac.is_match(line) {
            continue;
        }

        // Tầng 2: Chạy Regex trích xuất & Tầng 3: Kiểm tra Shannon Entropy
        for rule in rules {
            for cap in rule.regex.captures_iter(line) {
                let Some(m) = cap.get(1).or_else(|| cap.get(0)) else {
                    continue;
                };
                let secret_val = m.as_str();
                let entropy = shannon_entropy(secret_val.as_bytes());

                if entropy >= rule.min_entropy {
                    findings.push(Finding {
                        file: file_str.clone(),
                        line_num: idx + 1,
                        rule_id: rule.id,
                        rule_name: rule.name,
                        entropy,
                        masked_match: mask_secret(secret_val),
                    });
                }
            }
        }
    }

    findings
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let target_dir = args.first().map(String::as_str).unwrap_or(".");

    let ac = match AhoCorasick::builder()
        .ascii_case_insensitive(true)
        .build(PREFILTER_KEYWORDS)
    {
        Ok(a) => a,
        Err(e) => {
            eprintln!("[ERROR] Loi khoi tao Aho-Corasick: {e}");
            return ExitCode::from(2);
        }
    };

    let rules = match build_rules() {
        Ok(r) => r,
        Err(e) => {
            eprintln!("[ERROR] Loi khoi tao Regex rules: {e}");
            return ExitCode::from(2);
        }
    };

    // Thu thập danh sách tệp hợp lệ (bỏ qua .git, target, node_modules...)
    let files: Vec<PathBuf> = WalkDir::new(target_dir)
        .into_iter()
        .filter_entry(|e| !is_ignored_dir(e))
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_file())
        .map(|e| e.into_path())
        .collect();

    println!(
        "[SECRET-SCANNER] Dang quet {} tep song song bang Rayon tai '{}'...\n",
        files.len(),
        target_dir
    );

    // Quét song song tất cả các tệp trên toàn bộ nhân CPU
    let mut all_findings: Vec<Finding> = files
        .par_iter()
        .flat_map(|path| scan_file(path, &ac, &rules))
        .collect();

    all_findings.sort_by(|a, b| a.file.cmp(&b.file).then(a.line_num.cmp(&b.line_num)));

    if all_findings.is_empty() {
        println!("[PASS] Khong phat hien secret/key bi lo trong ma nguon.");
        ExitCode::SUCCESS
    } else {
        for f in &all_findings {
            println!(
                "  [LEAK][{}] {}:{} | {} | match={} (entropy={:.2})",
                f.rule_id, f.file, f.line_num, f.rule_name, f.masked_match, f.entropy
            );
        }
        println!(
            "\n[FAIL] Phat hien {} nghi van lo secret! (Tra ve exit code 1 de chan git commit)",
            all_findings.len()
        );
        ExitCode::FAILURE
    }
}

// 4. Chạy và kiểm chứng trên PowerShell
// # 1. Tạo thư mục test chứa cả secret thật giả lập lẫn chuỗi mẫu entropy thấp
// New-Item -ItemType Directory -Force .\sample_repo | Out-Null
// @"
// # Chuỗi mẫu entropy thấp -> KHÔNG báo động giả
// api_key = "aaaaaaaaaaaaaaaaaaaa"

// # Secret thật giả lập -> PHẢI BẮT ĐƯỢC
// AWS_KEY = "AKIAIOSFODNN7EXAMPLE"
// api_key = "9f8c2e7b1d40593a8e2f7c1b4d6a9e3f"
// # Dòng có chú thích bỏ qua -> KHÔNG báo
// token = "x9K2mP7qR4vW8zB1nL5cT3yJ6hF0dG" # secret-scanner:ignore
// "@ | Set-Content -Encoding utf8 .\sample_repo\config.env

// # 2. Chạy quét và kiểm tra exit code ($LASTEXITCODE phải bằng 1)
// cargo run -- .\sample_repo
// echo "ExitCode = $LASTEXITCODE"

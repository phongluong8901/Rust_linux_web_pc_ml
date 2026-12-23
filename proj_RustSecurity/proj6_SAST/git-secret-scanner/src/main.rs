// Sang Bước 2 (bước cuối của git-secret-scanner): bổ sung 3 tính năng để dùng trực tiếp trong quy trình Git & CI/CD:

// Chế độ --staged: Gọi git diff --cached --name-only --diff-filter=ACMR để chỉ quét đúng các tệp vừa git add — chạy cực nhanh khi gắn vào .git/hooks/pre-commit.
// Tệp loại trừ .secretignore: Đọc danh sách đường dẫn/từ khóa cần bỏ qua (mỗi dòng 1 mẫu, hỗ trợ comment #) để tránh báo động giả trên tệp test/fixture.
// Báo cáo --json: Xuất kết quả định dạng JSON có cấu trúc cho GitHub Actions / GitLab CI.

use aho_corasick::AhoCorasick;
use rayon::prelude::*;
use regex::Regex;
use serde::Serialize; // [M]
use std::collections::HashMap;
use std::env;
use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode}; // [M] Gọi `git diff --cached` cho chế độ --staged
use walkdir::{DirEntry, WalkDir};

const MAX_FILE_SIZE: u64 = 2 * 1024 * 1024;
const IGNORE_FILE: &str = ".secretignore"; // [M]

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
    min_entropy: f64,
}

#[derive(Debug, Serialize)]
struct Finding {
    file: String,
    line_num: usize,
    rule_id: &'static str,
    rule_name: &'static str,
    entropy: f64,
    masked_match: String,
}

#[derive(Debug, Serialize)]
struct ScanReport {
    mode: &'static str,
    files_scanned: usize,
    leaks_found: usize,
    findings: Vec<Finding>,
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

fn mask_secret(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    if chars.len() <= 10 {
        return "***".to_string();
    }
    let head: String = chars[..4].iter().collect();
    let tail: String = chars[chars.len() - 4..].iter().collect();
    format!("{head}****{tail}")
}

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

// [M] Đọc file .secretignore (mỗi dòng 1 chuỗi đường dẫn cần bỏ qua, bỏ qua dòng bắt đầu bằng '#')
fn load_ignore_patterns(base_dir: &Path) -> Vec<String> {
    let candidates = [base_dir.join(IGNORE_FILE), PathBuf::from(IGNORE_FILE)];
    for path in candidates {
        if let Ok(content) = fs::read_to_string(&path) {
            return content
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty() && !l.starts_with('#'))
                .map(|l| l.replace('\\', "/"))
                .collect();
        }
    }
    Vec::new()
}

fn is_path_ignored(path: &Path, patterns: &[String]) -> bool {
    let norm = path.to_string_lossy().replace('\\', "/");
    patterns.iter().any(|p| norm.contains(p.as_str()))
}

// [M] Lấy danh sách tệp đang được stage trong Git (Added, Copied, Modified, Renamed)
fn collect_staged_files(repo_dir: &str) -> Result<Vec<PathBuf>, Box<dyn Error>> {
    let output = Command::new("git")
        .args([
            "-C",
            repo_dir,
            "diff",
            "--cached",
            "--name-only",
            "--diff-filter=ACMR",
        ])
        .output()?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("Lenh 'git diff --cached' that bai: {}", stderr.trim()).into());
    }

    let base = Path::new(repo_dir);
    let files = String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(|rel| base.join(rel))
        .filter(|p| p.is_file())
        .collect();
    Ok(files)
}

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
            3.8,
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
        if line.contains("secret-scanner:ignore") {
            continue;
        }
        if !ac.is_match(line) {
            continue;
        }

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
                        entropy: (entropy * 100.0).round() / 100.0,
                        masked_match: mask_secret(secret_val),
                    });
                }
            }
        }
    }

    findings
}

fn main() -> ExitCode {
    let raw_args: Vec<String> = env::args().skip(1).collect();
    let staged_mode = raw_args.iter().any(|a| a == "--staged");
    let json_mode = raw_args.iter().any(|a| a == "--json");
    let positional: Vec<String> = raw_args
        .into_iter()
        .filter(|a| a != "--staged" && a != "--json")
        .collect();

    if positional.first().map(String::as_str) == Some("--help") {
        println!(
            "git-secret-scanner v2 - Quet secret da luong + --staged + .secretignore + --json"
        );
        println!("Cach dung: cargo run -- [thu_muc] [--staged] [--json]");
        return ExitCode::SUCCESS;
    }

    let target_dir = positional.first().map(String::as_str).unwrap_or(".");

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

    let ignore_patterns = load_ignore_patterns(Path::new(target_dir));

    let files: Vec<PathBuf> = if staged_mode {
        match collect_staged_files(target_dir) {
            Ok(list) => list
                .into_iter()
                .filter(|p| !is_path_ignored(p, &ignore_patterns))
                .collect(),
            Err(e) => {
                eprintln!("[ERROR] {e}");
                return ExitCode::from(2);
            }
        }
    } else {
        WalkDir::new(target_dir)
            .into_iter()
            .filter_entry(|e| !is_ignored_dir(e))
            .filter_map(Result::ok)
            .filter(|e| e.file_type().is_file())
            .map(|e| e.into_path())
            .filter(|p| !is_path_ignored(p, &ignore_patterns))
            .collect()
    };

    let mut all_findings: Vec<Finding> = files
        .par_iter()
        .flat_map(|path| scan_file(path, &ac, &rules))
        .collect();

    all_findings.sort_by(|a, b| a.file.cmp(&b.file).then(a.line_num.cmp(&b.line_num)));

    let has_leaks = !all_findings.is_empty();

    if json_mode {
        let report = ScanReport {
            mode: if staged_mode { "staged" } else { "directory" },
            files_scanned: files.len(),
            leaks_found: all_findings.len(),
            findings: all_findings,
        };
        if let Ok(text) = serde_json::to_string_pretty(&report) {
            println!("{text}");
        }
    } else {
        println!(
            "[SECRET-SCANNER] Mode={} | Da quet {} tep (bo qua {} mau .secretignore)\n",
            if staged_mode { "staged" } else { "directory" },
            files.len(),
            ignore_patterns.len()
        );
        if !has_leaks {
            println!("[PASS] Khong phat hien secret/key bi lo.");
        } else {
            for f in &all_findings {
                println!(
                    "  [LEAK][{}] {}:{} | {} | match={} (entropy={:.2})",
                    f.rule_id, f.file, f.line_num, f.rule_name, f.masked_match, f.entropy
                );
            }
            println!(
                "\n[FAIL] Phat hien {} nghi van lo secret! (exit code 1)",
                all_findings.len()
            );
        }
    }

    if has_leaks {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

// 3. Chạy và kiểm chứng trên PowerShell
// # 1. Xuất báo cáo JSON cho thư mục mẫu
// cargo run -- .\sample_repo --json

// # 2. Thử tạo .secretignore để bỏ qua config.env -> phải trả về [PASS] (ExitCode = 0)
// "config.env" | Set-Content -Encoding utf8 .\sample_repo\.secretignore
// cargo run -- .\sample_repo
// echo "ExitCode = $LASTEXITCODE"

// # 3. Xóa .secretignore sau khi test xong
// Remove-Item .\sample_repo\.secretignore

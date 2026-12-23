use aho_corasick::AhoCorasick;
use memmap2::Mmap;
use rayon::prelude::*;
use regex::bytes::Regex as BytesRegex;
use std::collections::HashSet;
use std::env;
use std::error::Error;
use std::fs::File;
use std::path::{Path, PathBuf};
use walkdir::{DirEntry, WalkDir};

const IGNORED_DIRS: &[&str] = &[".git", "target", "node_modules"];

// =========================================================================
// 1. MÔ HÌNH LUẬT KIỂU YARA (TEXT, HEX WILDCARD, BYTE REGEX & CONDITION)
// =========================================================================
#[derive(Clone, Copy)]
enum Condition {
    All, // AND: tất cả pattern trong rule phải khớp
    Any, // OR: chỉ cần ít nhất 1 pattern khớp
}

enum PatternKind {
    Text(usize),          // Lưu chỉ số (ID) trong bộ Aho-Corasick dùng chung
    Hex(Vec<Option<u8>>), // None đại diện cho wildcard `??`
    Regex(BytesRegex),
}

struct RulePattern {
    id: &'static str,
    kind: PatternKind,
}

struct YaraRule {
    name: &'static str,
    severity: &'static str,
    description: &'static str,
    magic: Option<&'static [u8]>, // Kiểm tra magic bytes ở đầu file (vd: b"MZ")
    max_size: Option<usize>,      // Giới hạn kích thước file tối đa
    condition: Condition,
    patterns: Vec<RulePattern>,
}

struct ScanMatch {
    file: String,
    rule_name: &'static str,
    severity: &'static str,
    description: &'static str,
    matched_ids: Vec<String>,
}

// Parse chuỗi hex có wildcard, vd: "4D 5A ?? 00 03" -> [Some(0x4D), Some(0x5A), None, Some(0x00), Some(0x03)]
fn parse_hex_pattern(spec: &str) -> Result<Vec<Option<u8>>, Box<dyn Error>> {
    let mut out = Vec::new();
    for tok in spec.split_whitespace() {
        if tok == "??" || tok == "?" {
            out.push(None);
        } else {
            let val = u8::from_str_radix(tok, 16)
                .map_err(|_| format!("Byte hex khong hop le trong rule: '{tok}'"))?;
            out.push(Some(val));
        }
    }
    if out.is_empty() {
        return Err("Mau hex rong".into());
    }
    Ok(out)
}

// Tìm vị trí đầu tiên khớp chuỗi byte hex có wildcard `??`
fn find_hex_wildcard(haystack: &[u8], needle: &[Option<u8>]) -> Option<usize> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return None;
    }
    let last_start = haystack.len() - needle.len();
    for i in 0..=last_start {
        let mut matched = true;
        for (j, expected) in needle.iter().enumerate() {
            if let Some(byte) = expected {
                if haystack[i + j] != *byte {
                    matched = false;
                    break;
                }
            }
        }
        if matched {
            return Some(i);
        }
    }
    None
}

// =========================================================================
// 2. XÂY DỰNG TẬP LUẬT MẪU + BIÊN DỊCH AHO-CORASICK DÙNG CHUNG
// =========================================================================
fn build_engine() -> Result<(AhoCorasick, Vec<YaraRule>), Box<dyn Error>> {
    let mut ac_texts: Vec<&'static str> = Vec::new();
    let mut add_text = |s: &'static str| -> PatternKind {
        let idx = ac_texts.len();
        ac_texts.push(s);
        PatternKind::Text(idx)
    };

    let rules = vec![
        // Luật 1: Phát hiện tệp thực thi Windows PE có chứa chuỗi API tiêm mã / thực thi
        YaraRule {
            name: "PE_Suspicious_API_Strings",
            severity: "HIGH",
            description: "Tep PE chua chuoi API thuong dung trong process injection",
            magic: Some(b"MZ"),
            max_size: Some(50 * 1024 * 1024),
            condition: Condition::Any,
            patterns: vec![
                RulePattern {
                    id: "$api_valloc",
                    kind: add_text("VirtualAllocEx"),
                },
                RulePattern {
                    id: "$api_wpm",
                    kind: add_text("WriteProcessMemory"),
                },
                RulePattern {
                    id: "$api_crt",
                    kind: add_text("CreateRemoteThread"),
                },
            ],
        },
        // Luật 2: Phát hiện dấu hiệu đóng gói UPX (Hex wildcard + Text)
        YaraRule {
            name: "Packed_UPX_Signature",
            severity: "MEDIUM",
            description: "Phat hien dau hieu section/header cua trinh nen UPX",
            magic: None,
            max_size: None,
            condition: Condition::Any,
            patterns: vec![
                RulePattern {
                    id: "$upx0",
                    kind: add_text("UPX0"),
                },
                RulePattern {
                    id: "$upx1",
                    kind: add_text("UPX1"),
                },
                RulePattern {
                    id: "$upx_hex",
                    kind: PatternKind::Hex(parse_hex_pattern("55 50 58 21 ?? ?? 00 00")?),
                },
            ],
        },
        // Luật 3: Phát hiện mẫu kịch bản PowerShell mã hóa hoặc reverse shell (AND)
        YaraRule {
            name: "Suspicious_Shell_Payload",
            severity: "HIGH",
            description: "Phat hien lenh PowerShell ma hoa hoac mau reverse shell",
            magic: None,
            max_size: Some(5 * 1024 * 1024),
            condition: Condition::Any,
            patterns: vec![
                RulePattern {
                    id: "$ps_enc",
                    kind: PatternKind::Regex(BytesRegex::new(
                        r"(?i)powershell(?:\.exe)?\s+.*(?:-enc|-encodedcommand)\s+[A-Za-z0-9+/=]{16,}",
                    )?),
                },
                RulePattern {
                    id: "$rev_sh",
                    kind: PatternKind::Regex(BytesRegex::new(
                        r"/bin/(?:ba)?sh\s+-i\s+>&\s+/dev/tcp/",
                    )?),
                },
            ],
        },
        // Luật 4: Demo khớp Hex Wildcard trên DOS Stub của PE (4D 5A 90 ?? 03 00) + chuỗi "This program"
        YaraRule {
            name: "PE_Standard_Header_AND_Stub",
            severity: "INFO",
            description: "Nhan dien tep PE chuan (khop ca Hex Wildcard lan DOS stub text)",
            magic: Some(b"MZ"),
            max_size: None,
            condition: Condition::All,
            patterns: vec![
                RulePattern {
                    id: "$mz_hex",
                    kind: PatternKind::Hex(parse_hex_pattern("4D 5A 90 ?? 03 00")?),
                },
                RulePattern {
                    id: "$dos_msg",
                    kind: add_text("This program cannot be run in DOS mode"),
                },
            ],
        },
    ];

    let ac = AhoCorasick::new(ac_texts)?;
    Ok((ac, rules))
}

// =========================================================================
// 3. QUÉT 1 TỆP ĐƠN LẺ BẰNG MEMMAP2 (CHẠY SONG SONG TRÊN RAYON)
// =========================================================================
fn scan_file(path: &Path, ac: &AhoCorasick, rules: &[YaraRule]) -> Vec<ScanMatch> {
    let mut matches = Vec::new();
    let Ok(file) = File::open(path) else {
        return matches;
    };
    let Ok(meta) = file.metadata() else {
        return matches;
    };
    if meta.len() == 0 {
        return matches;
    }

    // SAFETY: Tệp được mở chỉ đọc trong suốt quá trình quét tĩnh
    let Ok(mmap) = (unsafe { Mmap::map(&file) }) else {
        return matches;
    };
    let data: &[u8] = &mmap;

    // Duyệt Aho-Corasick đúng 1 lần duy nhất cho toàn bộ các chuỗi Text của mọi rule
    let mut ac_hits: HashSet<usize> = HashSet::new();
    for m in ac.find_iter(data) {
        ac_hits.insert(m.pattern().as_usize());
    }

    let file_str = path.to_string_lossy().replace('\\', "/");

    for rule in rules {
        // Kiểm tra điều kiện kích thước & magic bytes trước (short-circuit cực nhanh)
        if let Some(max_sz) = rule.max_size {
            if data.len() > max_sz {
                continue;
            }
        }
        if let Some(magic) = rule.magic {
            if !data.starts_with(magic) {
                continue;
            }
        }

        let mut hit_ids = Vec::new();
        for pat in &rule.patterns {
            let is_hit = match &pat.kind {
                PatternKind::Text(ac_idx) => ac_hits.contains(ac_idx),
                PatternKind::Hex(hex_pat) => find_hex_wildcard(data, hex_pat).is_some(),
                PatternKind::Regex(re) => re.is_match(data),
            };
            if is_hit {
                hit_ids.push(pat.id.to_string());
            }
        }

        let rule_matched = match rule.condition {
            Condition::All => hit_ids.len() == rule.patterns.len(),
            Condition::Any => !hit_ids.is_empty(),
        };

        if rule_matched {
            matches.push(ScanMatch {
                file: file_str.clone(),
                rule_name: rule.name,
                severity: rule.severity,
                description: rule.description,
                matched_ids: hit_ids,
            });
        }
    }

    matches
}

fn is_ignored_dir(entry: &DirEntry) -> bool {
    if !entry.file_type().is_dir() {
        return false;
    }
    entry
        .file_name()
        .to_str()
        .map(|n| IGNORED_DIRS.contains(&n))
        .unwrap_or(false)
}

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = env::args().skip(1).collect();
    let target = args.first().map(String::as_str).unwrap_or(".");

    let (ac, rules) = build_engine()?;

    let files: Vec<PathBuf> = WalkDir::new(target)
        .into_iter()
        .filter_entry(|e| !is_ignored_dir(e))
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_file())
        .map(|e| e.into_path())
        .collect();

    println!(
        "[MINI-YARA] Dang quet {} tep bang {} luat song song (Rayon + Mmap) tai '{}'...\n",
        files.len(),
        rules.len(),
        target
    );

    let mut all_matches: Vec<ScanMatch> = files
        .par_iter()
        .flat_map(|p| scan_file(p, &ac, &rules))
        .collect();

    all_matches.sort_by(|a, b| a.file.cmp(&b.file).then(a.rule_name.cmp(b.rule_name)));

    if all_matches.is_empty() {
        println!("[CLEAN] Khong phat hien tep nao khop voi tap luat.");
    } else {
        for m in &all_matches {
            println!(
                "  [MATCH][{}] {} -> {} (patterns: {})",
                m.severity,
                m.rule_name,
                m.file,
                m.matched_ids.join(", ")
            );
            println!("      Mo ta: {}", m.description);
        }
        println!(
            "\n[TONG KET] Phat hien {} luot khop luat.",
            all_matches.len()
        );
    }

    Ok(())
}

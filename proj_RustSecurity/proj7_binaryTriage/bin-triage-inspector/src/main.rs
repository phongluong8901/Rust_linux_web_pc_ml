use goblin::Object;
use memmap2::Mmap;
use regex::Regex; // [M]
use serde::Serialize; // [M]
use std::collections::BTreeSet;
use std::env;
use std::error::Error;
use std::fs::File;
use std::path::Path;

const MIN_STRING_LEN: usize = 6; // [M] Độ dài chuỗi tối thiểu khi rút trích ASCII / UTF-16LE

const SENSITIVE_APIS: &[&str] = &[
    "VirtualAlloc",
    "VirtualAllocEx",
    "VirtualProtect",
    "WriteProcessMemory",
    "CreateRemoteThread",
    "NtCreateThreadEx",
    "SetWindowsHookEx",
    "LoadLibrary",
    "GetProcAddress",
    "WinExec",
    "ShellExecute",
    "CreateProcess",
    "URLDownloadToFile",
    "InternetOpen",
    "RegSetValue",
    "CryptEncrypt",
    "IsDebuggerPresent",
    "ptrace",
    "mprotect",
    "execve",
    "system",
    "popen",
    "dlopen",
    "socket",
    "connect",
];

// =========================================================================
// [M] CẤU TRÚC BÁO CÁO TRIAGE (DÙNG CHUNG CHO CONSOLE & --json)
// =========================================================================
#[derive(Debug, Serialize)]
struct SectionInfo {
    name: String,
    vaddr: String,
    raw_size: usize,
    entropy: f64,
    high_entropy: bool,
}

#[derive(Debug, Serialize)]
struct IocSummary {
    ascii_count: usize,
    utf16_count: usize,
    urls: Vec<String>,
    ipv4s: Vec<String>,
    registry_keys: Vec<String>,
}

#[derive(Debug, Serialize)]
struct TriageReport {
    file: String,
    size_bytes: usize,
    sha256: String,
    file_entropy: f64,
    format: String,
    entry_point: String,
    sections: Vec<SectionInfo>,
    total_imports: usize,
    sensitive_imports: Vec<String>,
    exports_sample: Vec<String>,
    iocs: IocSummary,
}

fn sha256_hex(data: &[u8]) -> String {
    let digest = Sha256::digest(data);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

fn shannon_entropy(data: &[u8]) -> f64 {
    if data.is_empty() {
        return 0.0;
    }
    let mut counts = [0usize; 256];
    for &b in data {
        counts[b as usize] += 1;
    }
    let len = data.len() as f64;
    counts.iter().filter(|&&c| c > 0).fold(0.0, |acc, &c| {
        let p = c as f64 / len;
        acc - p * p.log2()
    })
}

fn is_sensitive_api(name: &str) -> bool {
    SENSITIVE_APIS.iter().any(|api| {
        name.to_ascii_lowercase()
            .contains(&api.to_ascii_lowercase())
    })
}

// =========================================================================
// 1. [M] RÚT TRÍCH CHUỖI ASCII & UTF-16LE + LỌC IOC (URL / IPv4 / REGISTRY)
// =========================================================================
fn extract_ascii_strings(data: &[u8], min_len: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut buf = Vec::new();
    for &b in data {
        if (0x20..=0x7e).contains(&b) {
            buf.push(b);
        } else {
            if buf.len() >= min_len {
                out.push(String::from_utf8_lossy(&buf).into_owned());
            }
            buf.clear();
        }
    }
    if buf.len() >= min_len {
        out.push(String::from_utf8_lossy(&buf).into_owned());
    }
    out
}

// Windows binary thường lưu đường dẫn/URL/Registry dạng UTF-16LE (byte in được xen kẽ 0x00)
fn extract_utf16le_strings(data: &[u8], min_len: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut buf = Vec::new();
    let mut i = 0;
    while i + 1 < data.len() {
        let lo = data[i];
        let hi = data[i + 1];
        if hi == 0 && (0x20..=0x7e).contains(&lo) {
            buf.push(lo);
            i += 2;
        } else {
            if buf.len() >= min_len {
                out.push(String::from_utf8_lossy(&buf).into_owned());
            }
            buf.clear();
            i += 1;
        }
    }
    if buf.len() >= min_len {
        out.push(String::from_utf8_lossy(&buf).into_owned());
    }
    out
}

fn extract_iocs(data: &[u8]) -> Result<IocSummary, Box<dyn Error>> {
    let ascii = extract_ascii_strings(data, MIN_STRING_LEN);
    let utf16 = extract_utf16le_strings(data, MIN_STRING_LEN);

    let re_url = Regex::new(r#"https?://[A-Za-z0-9\-._~:/?#\[\]@!$&'()*+,;=%]{4,}"#)?;
    let re_ip = Regex::new(
        r"\b(?:(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)\.){3}(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)\b",
    )?;
    let re_reg =
        Regex::new(r"(?i)(?:HKEY_[A-Z_]+|HKLM|HKCU|SOFTWARE\\Microsoft\\Windows)\\[^\s\x00]{4,}")?;

    let mut urls = BTreeSet::new();
    let mut ipv4s = BTreeSet::new();
    let mut registry_keys = BTreeSet::new();

    for s in ascii.iter().chain(utf16.iter()) {
        for m in re_url.find_iter(s) {
            urls.insert(m.as_str().to_string());
        }
        for m in re_ip.find_iter(s) {
            let ip = m.as_str();
            // Bỏ qua các chuỗi version phổ biến dễ nhầm với IP như 0.0.0.0
            if !ip.starts_with("0.") {
                ipv4s.insert(ip.to_string());
            }
        }
        for m in re_reg.find_iter(s) {
            registry_keys.insert(m.as_str().to_string());
        }
    }

    Ok(IocSummary {
        ascii_count: ascii.len(),
        utf16_count: utf16.len(),
        urls: urls.into_iter().take(20).collect(),
        ipv4s: ipv4s.into_iter().take(20).collect(),
        registry_keys: registry_keys.into_iter().take(20).collect(),
    })
}

// =========================================================================
// 2. PHÂN TÍCH CẤU TRÚC PE / ELF / MACH-O -> TRẢ VỀ DỮ LIỆU CHUẨN HÓA
// =========================================================================
fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

fn parse_binary(
    bytes: &[u8],
) -> Result<
    (
        String,
        String,
        Vec<SectionInfo>,
        usize,
        Vec<String>,
        Vec<String>,
    ),
    Box<dyn Error>,
> {
    match Object::parse(bytes)? {
        Object::PE(pe) => {
            let fmt = if pe.is_64 {
                "PE32+ (64-bit)".to_string()
            } else {
                "PE32 (32-bit)".to_string()
            };
            let entry = format!("0x{:x}", pe.entry);

            let sections = pe
                .sections
                .iter()
                .map(|sec| {
                    let name = sec.name().unwrap_or("<invalid>").to_string();
                    let offset = sec.pointer_to_raw_data as usize;
                    let size = sec.size_of_raw_data as usize;
                    let slice = bytes
                        .get(offset..offset.saturating_add(size))
                        .unwrap_or(&[]);
                    let ent = round2(shannon_entropy(slice));
                    SectionInfo {
                        name,
                        vaddr: format!("0x{:08x}", sec.virtual_address),
                        raw_size: size,
                        entropy: ent,
                        high_entropy: ent >= 7.0,
                    }
                })
                .collect();

            let mut sensitive: Vec<String> = pe
                .imports
                .iter()
                .filter(|imp| is_sensitive_api(&imp.name))
                .map(|imp| format!("{}!{}", imp.dll, imp.name))
                .collect();
            sensitive.sort();
            sensitive.dedup();

            let exports: Vec<String> = pe
                .exports
                .iter()
                .take(15)
                .map(|e| e.name.unwrap_or("<ordinal>").to_string())
                .collect();

            Ok((fmt, entry, sections, pe.imports.len(), sensitive, exports))
        }
        Object::Elf(elf) => {
            let fmt = if elf.is_64 {
                "ELF (64-bit)".to_string()
            } else {
                "ELF (32-bit)".to_string()
            };
            let entry = format!("0x{:x}", elf.entry);

            let sections = elf
                .section_headers
                .iter()
                .filter_map(|sh| {
                    let name = elf.shdr_strtab.get_at(sh.sh_name).unwrap_or("");
                    if name.is_empty() || sh.sh_size == 0 {
                        return None;
                    }
                    let offset = sh.sh_offset as usize;
                    let size = sh.sh_size as usize;
                    let slice = bytes
                        .get(offset..offset.saturating_add(size))
                        .unwrap_or(&[]);
                    let ent = round2(shannon_entropy(slice));
                    Some(SectionInfo {
                        name: name.to_string(),
                        vaddr: format!("0x{:08x}", sh.sh_addr),
                        raw_size: size,
                        entropy: ent,
                        high_entropy: ent >= 7.0,
                    })
                })
                .collect();

            let mut total_imports = 0usize;
            let mut sensitive = Vec::new();
            for sym in &elf.dynsyms {
                if sym.is_import() {
                    total_imports += 1;
                    if let Some(name) = elf.dynstrtab.get_at(sym.st_name) {
                        if is_sensitive_api(name) {
                            sensitive.push(name.to_string());
                        }
                    }
                }
            }
            sensitive.sort();
            sensitive.dedup();

            Ok((fmt, entry, sections, total_imports, sensitive, Vec::new()))
        }
        Object::Mach(mach) => match mach {
            goblin::mach::Mach::Binary(macho) => {
                let fmt = if macho.is_64 {
                    "Mach-O (64-bit)".to_string()
                } else {
                    "Mach-O (32-bit)".to_string()
                };
                let entry = format!("0x{:x}", macho.entry);
                let mut sections = Vec::new();
                for seg in &macho.segments {
                    if let Ok(secs) = seg.sections() {
                        for (sec, _) in secs {
                            let name = sec.name().unwrap_or("<invalid>").to_string();
                            let offset = sec.offset as usize;
                            let size = sec.size as usize;
                            let slice = bytes
                                .get(offset..offset.saturating_add(size))
                                .unwrap_or(&[]);
                            let ent = round2(shannon_entropy(slice));
                            sections.push(SectionInfo {
                                name,
                                vaddr: format!("0x{:08x}", sec.addr),
                                raw_size: size,
                                entropy: ent,
                                high_entropy: ent >= 7.0,
                            });
                        }
                    }
                }
                Ok((fmt, entry, sections, 0, Vec::new(), Vec::new()))
            }
            goblin::mach::Mach::Fat(fat) => Ok((
                format!("Mach-O Fat ({} arches)", fat.narches),
                "-".to_string(),
                Vec::new(),
                0,
                Vec::new(),
                Vec::new(),
            )),
        },
        other => Err(format!("Dinh dang khong ho tro triage: {other:?}").into()),
    }
}

fn print_report(r: &TriageReport) {
    println!("================ BINARY TRIAGE INSPECTOR v2 ================");
    println!("File        : {}", r.file);
    println!("Format      : {} | Entry: {}", r.format, r.entry_point);
    println!(
        "Size        : {} bytes | File Entropy: {:.2}/8.00",
        r.size_bytes, r.file_entropy
    );
    println!("SHA-256     : {}", r.sha256);

    println!("\n--- SECTIONS & ENTROPY ({}) ---", r.sections.len());
    for s in &r.sections {
        let flag = if s.high_entropy {
            " [PACKED/ENCRYPTED?]"
        } else {
            ""
        };
        println!(
            "  {:<16} | VAddr: {} | RawSize: {:>10} B | Entropy: {:.2}{}",
            s.name, s.vaddr, s.raw_size, s.entropy, flag
        );
    }

    println!(
        "\n--- SENSITIVE IMPORTS ({} / {} tong) ---",
        r.sensitive_imports.len(),
        r.total_imports
    );
    if r.sensitive_imports.is_empty() {
        println!("  Khong phat hien API nhay cam.");
    } else {
        for api in r.sensitive_imports.iter().take(20) {
            println!("  - {api}");
        }
    }

    println!(
        "\n--- STRINGS & IOCS (ASCII: {}, UTF-16LE: {}) ---",
        r.iocs.ascii_count, r.iocs.utf16_count
    );
    if !r.iocs.urls.is_empty() {
        println!("  [URLs] ({}):", r.iocs.urls.len());
        for u in r.iocs.urls.iter().take(10) {
            println!("    - {u}");
        }
    }
    if !r.iocs.ipv4s.is_empty() {
        println!("  [IPv4] ({}):", r.iocs.ipv4s.len());
        for ip in r.iocs.ipv4s.iter().take(10) {
            println!("    - {ip}");
        }
    }
    if !r.iocs.registry_keys.is_empty() {
        println!("  [Registry] ({}):", r.iocs.registry_keys.len());
        for reg in r.iocs.registry_keys.iter().take(10) {
            println!("    - {reg}");
        }
    }
    if r.iocs.urls.is_empty() && r.iocs.ipv4s.is_empty() && r.iocs.registry_keys.is_empty() {
        println!("  Khong phat hien IOC URL/IP/Registry noi bat.");
    }
    println!("============================================================");
}

fn main() -> Result<(), Box<dyn Error>> {
    let raw_args: Vec<String> = env::args().skip(1).collect();
    let json_mode = raw_args.iter().any(|a| a == "--json");
    let args: Vec<String> = raw_args.into_iter().filter(|a| a != "--json").collect();

    let Some(target) = args.first() else {
        println!("bin-triage-inspector v2 - PE/ELF/Mach-O + Entropy + ASCII/UTF-16 IOC + JSON");
        println!("Cach dung: cargo run -- <duong_dan_file_binary> [--json]");
        return Ok(());
    };

    let path = Path::new(target);
    let file = File::open(path)?;
    // SAFETY: Tệp được mở chỉ đọc trong quá trình phân tích tĩnh
    let mmap = unsafe { Mmap::map(&file)? };

    let (format, entry_point, sections, total_imports, sensitive_imports, exports_sample) =
        parse_binary(&mmap)?;
    let iocs = extract_iocs(&mmap)?;

    let report = TriageReport {
        file: path.to_string_lossy().replace('\\', "/"),
        size_bytes: mmap.len(),
        sha256: sha256_hex(&mmap),
        file_entropy: round2(shannon_entropy(&mmap)),
        format,
        entry_point,
        sections,
        total_imports,
        sensitive_imports,
        exports_sample,
        iocs,
    };

    if json_mode {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        print_report(&report);
    }

    Ok(())
}

// 3. Chạy và kiểm chứng trên PowerShell
// # 1. Chạy triage đầy đủ (kèm lọc URL/IP/Registry từ ASCII & UTF-16LE) trên notepad.exe
// cargo run -- C:\Windows\System32\notepad.exe

// # 2. Xuất báo cáo triage định dạng JSON để lưu hoặc nạp vào SIEM
// cargo run -- .\target\debug\bin-triage-inspector.exe --json | Set-Content -Encoding utf8 triage_report.json
// Get-Content triage_report.json -TotalCount 35

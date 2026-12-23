use goblin::Object;
use memmap2::Mmap;
use sha2::{Digest, Sha256};
use std::env;
use std::error::Error;
use std::fs::File;
use std::path::Path;

// Danh sách các API/Hàm hệ thống nhạy cảm cần chú ý khi triage mã độc
const SENSITIVE_APIS: &[&str] = &[
    // Windows Process Injection / Memory / Execution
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
    // Linux / POSIX Execution & Memory
    "ptrace",
    "mprotect",
    "execve",
    "system",
    "popen",
    "dlopen",
    "socket",
    "connect",
];

fn sha256_hex(data: &[u8]) -> String {
    let digest = Sha256::digest(data);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

// Tính Shannon Entropy (0.0 -> 8.0): >= 7.0 thường là vùng bị nén (packed) hoặc mã hóa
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

fn print_section_row(name: &str, vaddr: u64, raw_size: usize, entropy: f64) {
    let flag = if entropy >= 7.0 {
        " [HIGH ENTROPY: PACKED/ENCRYPTED?]"
    } else {
        ""
    };
    println!(
        "  {:<16} | VAddr: 0x{:08x} | RawSize: {:>10} B | Entropy: {:.2}{}",
        name, vaddr, raw_size, entropy, flag
    );
}

// =========================================================================
// 1. PHÂN TÍCH PE (WINDOWS .EXE / .DLL)
// =========================================================================
fn inspect_pe(pe: &goblin::pe::PE, bytes: &[u8]) {
    println!(
        "Format      : PE ({})",
        if pe.is_64 {
            "PE32+ / 64-bit"
        } else {
            "PE32 / 32-bit"
        }
    );
    println!("Entry Point : 0x{:x}", pe.entry);
    println!("Sections    : {}", pe.sections.len());
    println!("\n--- SECTIONS & ENTROPY ---");

    for sec in &pe.sections {
        let name = sec.name().unwrap_or("<invalid>");
        let offset = sec.pointer_to_raw_data as usize;
        let size = sec.size_of_raw_data as usize;
        let slice = bytes
            .get(offset..offset.saturating_add(size))
            .unwrap_or(&[]);
        let ent = shannon_entropy(slice);
        print_section_row(name, sec.virtual_address as u64, size, ent);
    }

    println!("\n--- IMPORTS (Tong: {}) ---", pe.imports.len());
    let mut flagged = Vec::new();
    for imp in &pe.imports {
        if is_sensitive_api(&imp.name) {
            flagged.push(format!("{}!{}", imp.dll, imp.name));
        }
    }
    flagged.sort();
    flagged.dedup();

    if flagged.is_empty() {
        println!("  Khong phat hien API nhay cam trong danh sach theo doi.");
    } else {
        println!("  [!] Phat hien {} API nhay cam:", flagged.len());
        for api in flagged.iter().take(25) {
            println!("      - {api}");
        }
    }

    if !pe.exports.is_empty() {
        println!("\n--- EXPORTS (Tong: {}) ---", pe.exports.len());
        for exp in pe.exports.iter().take(15) {
            println!("  - {}", exp.name.unwrap_or("<ordinal>"));
        }
    }
}

// =========================================================================
// 2. PHÂN TÍCH ELF (LINUX BINARY / SHARED OBJECT)
// =========================================================================
fn inspect_elf(elf: &goblin::elf::Elf, bytes: &[u8]) {
    println!(
        "Format      : ELF ({})",
        if elf.is_64 { "64-bit" } else { "32-bit" }
    );
    println!("Entry Point : 0x{:x}", elf.entry);
    println!("Sections    : {}", elf.section_headers.len());
    println!("\n--- SECTIONS & ENTROPY ---");

    for sh in &elf.section_headers {
        let name = elf.shdr_strtab.get_at(sh.sh_name).unwrap_or("");
        if name.is_empty() || sh.sh_size == 0 {
            continue;
        }
        let offset = sh.sh_offset as usize;
        let size = sh.sh_size as usize;
        let slice = bytes
            .get(offset..offset.saturating_add(size))
            .unwrap_or(&[]);
        let ent = shannon_entropy(slice);
        print_section_row(name, sh.sh_addr, size, ent);
    }

    let mut flagged = Vec::new();
    let mut total_imports = 0usize;
    for sym in &elf.dynsyms {
        if sym.is_import() {
            total_imports += 1;
            if let Some(name) = elf.dynstrtab.get_at(sym.st_name) {
                if is_sensitive_api(name) {
                    flagged.push(name.to_string());
                }
            }
        }
    }
    flagged.sort();
    flagged.dedup();

    println!("\n--- DYNAMIC IMPORTS (Tong: {total_imports}) ---");
    if flagged.is_empty() {
        println!("  Khong phat hien ham nhay cam trong danh sach theo doi.");
    } else {
        println!("  [!] Phat hien {} ham nhay cam:", flagged.len());
        for api in flagged.iter().take(25) {
            println!("      - {api}");
        }
    }
}

// =========================================================================
// 3. PHÂN TÍCH MACH-O (MACOS)
// =========================================================================
fn inspect_macho(mach: &goblin::mach::Mach, bytes: &[u8]) {
    match mach {
        goblin::mach::Mach::Binary(macho) => {
            println!(
                "Format      : Mach-O ({})",
                if macho.is_64 { "64-bit" } else { "32-bit" }
            );
            println!("Entry Point : 0x{:x}", macho.entry);
            println!("\n--- SECTIONS & ENTROPY ---");
            for seg in &macho.segments {
                if let Ok(sections) = seg.sections() {
                    for (sec, _) in sections {
                        let name = sec.name().unwrap_or("<invalid>");
                        let offset = sec.offset as usize;
                        let size = sec.size as usize;
                        let slice = bytes
                            .get(offset..offset.saturating_add(size))
                            .unwrap_or(&[]);
                        let ent = shannon_entropy(slice);
                        print_section_row(name, sec.addr, size, ent);
                    }
                }
            }
        }
        goblin::mach::Mach::Fat(fat) => {
            println!(
                "Format      : Mach-O Fat/Universal Binary ({} architectures)",
                fat.narches
            );
        }
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = env::args().skip(1).collect();
    let Some(target) = args.first() else {
        println!("bin-triage-inspector - Phan tich tinh PE / ELF / Mach-O");
        println!("Cach dung: cargo run -- <duong_dan_file_binary>");
        println!("Vi du    : cargo run -- C:\\Windows\\System32\\notepad.exe");
        return Ok(());
    };

    let path = Path::new(target);
    let file = File::open(path)?;
    // SAFETY: Tệp được mở chỉ đọc (read-only) trong suốt quá trình phân tích tĩnh
    let mmap = unsafe { Mmap::map(&file)? };

    let total_entropy = shannon_entropy(&mmap);
    let sha256 = sha256_hex(&mmap);

    println!("================ BINARY TRIAGE INSPECTOR ================");
    println!("File        : {}", path.display());
    println!("Size        : {} bytes", mmap.len());
    println!("SHA-256     : {sha256}");
    println!("File Entropy: {total_entropy:.2}/8.00");
    println!("---------------------------------------------------------");

    match Object::parse(&mmap)? {
        Object::PE(pe) => inspect_pe(&pe, &mmap),
        Object::Elf(elf) => inspect_elf(&elf, &mmap),
        Object::Mach(mach) => inspect_macho(&mach, &mmap),
        other => println!("Dinh dang khong ho tro triage chi tiet: {other:?}"),
    }

    println!("=========================================================");
    Ok(())
}

// 4. Chạy và kiểm chứng trên PowerShell
// # 1. Tự phân tích chính file thực thi Windows vừa biên dịch
// cargo run -- .\target\debug\bin-triage-inspector.exe

// # 2. Phân tích thử notepad.exe của Windows để xem các section (.text, .rdata, .rsrc) và API import
// cargo run -- C:\Windows\System32\notepad.exe

// Sang Bước 2 (bước cuối của capstone-disasm-cli & khép lại Nhóm 7): nâng cấp trình tháo gỡ mã máy với 3 tính năng (không cần thêm crate vào Cargo.toml):

// Tháo gỡ theo --symbol <tên>: Tự động tra cứu bảng symbol (syms/dynsyms trên ELF hoặc exports trên PE) để nhảy thẳng tới địa chỉ hàm cần phân tích.
// Tháo gỡ theo --offset <hex>: Cho phép tháo gỡ trực tiếp tại một vị trí byte bất kỳ trong tệp (vd: --offset 0x1000).
// Giải mã chuỗi tham chiếu RIP-relative (x86_64): Khi gặp lệnh dạng lea reg, [rip + 0x...], tự động tính địa chỉ đích next_rip + disp, ánh xạ về vùng .rdata/.rodata và in luôn chuỗi ASCII được tham chiếu ngay cuối dòng hợp ngữ (; str: "...").

use capstone::prelude::*;
use goblin::elf::header::{EM_386, EM_AARCH64, EM_X86_64};
use goblin::Object;
use std::env;
use std::error::Error;
use std::fs;
use std::path::Path;

#[derive(Debug, Clone, Copy)]
enum TargetArch {
    X86_64,
    X86_32,
    Arm64,
}

// [M] Ánh xạ thống nhất giữa Địa chỉ ảo (VA) và Vị trí trong tệp (File Offset) cho mọi section
#[derive(Debug, Clone)]
struct SectionRange {
    name: String,
    va_start: u64,
    va_end: u64,
    file_offset: usize,
    raw_size: usize,
}

struct BinaryContext {
    format: &'static str,
    arch: TargetArch,
    entry_va: u64,
    sections: Vec<SectionRange>,
    symbols: Vec<(String, u64)>, // (tên symbol/export, địa chỉ VA)
}

impl BinaryContext {
    // Ánh xạ VA -> (tên section, file_offset, số byte còn lại trong section)
    fn va_to_file_offset(&self, va: u64) -> Option<(&str, usize, usize)> {
        for s in &self.sections {
            if va >= s.va_start && va < s.va_end {
                let delta = (va - s.va_start) as usize;
                if delta < s.raw_size {
                    return Some((&s.name, s.file_offset + delta, s.raw_size - delta));
                }
            }
        }
        None
    }

    // Ánh xạ File Offset -> (tên section, VA, số byte còn lại)
    fn offset_to_va(&self, offset: usize) -> Option<(&str, u64, usize)> {
        for s in &self.sections {
            if offset >= s.file_offset && offset < s.file_offset + s.raw_size {
                let delta = offset - s.file_offset;
                return Some((&s.name, s.va_start + delta as u64, s.raw_size - delta));
            }
        }
        None
    }
}

// =========================================================================
// 1. PARSE PE / ELF -> XÂY DỰNG BẢNG SECTION & SYMBOL
// =========================================================================
fn parse_binary_context(bytes: &[u8]) -> Result<BinaryContext, Box<dyn Error>> {
    match Object::parse(bytes)? {
        Object::PE(pe) => {
            let arch = if pe.is_64 {
                TargetArch::X86_64
            } else {
                TargetArch::X86_32
            };
            let image_base = pe.image_base as u64;
            let entry_va = image_base.saturating_add(pe.entry as u64);

            let sections = pe
                .sections
                .iter()
                .map(|sec| {
                    let va_start = image_base.saturating_add(sec.virtual_address as u64);
                    let span = sec.virtual_size.max(sec.size_of_raw_data) as u64;
                    SectionRange {
                        name: sec.name().unwrap_or("<unknown>").to_string(),
                        va_start,
                        va_end: va_start.saturating_add(span),
                        file_offset: sec.pointer_to_raw_data as usize,
                        raw_size: sec.size_of_raw_data as usize,
                    }
                })
                .collect();

            let mut symbols = Vec::new();
            for exp in &pe.exports {
                if let Some(name) = exp.name {
                    symbols.push((name.to_string(), image_base.saturating_add(exp.rva as u64)));
                }
            }

            Ok(BinaryContext {
                format: if pe.is_64 {
                    "PE32+ (64-bit)"
                } else {
                    "PE32 (32-bit)"
                },
                arch,
                entry_va,
                sections,
                symbols,
            })
        }

        Object::Elf(elf) => {
            let arch = match elf.header.e_machine {
                EM_X86_64 => TargetArch::X86_64,
                EM_386 => TargetArch::X86_32,
                EM_AARCH64 => TargetArch::Arm64,
                other => return Err(format!("Kien truc ELF chua ho tro: e_machine={other}").into()),
            };

            let sections = elf
                .section_headers
                .iter()
                .filter(|sh| sh.sh_size > 0)
                .map(|sh| SectionRange {
                    name: elf
                        .shdr_strtab
                        .get_at(sh.sh_name)
                        .unwrap_or("<unknown>")
                        .to_string(),
                    va_start: sh.sh_addr,
                    va_end: sh.sh_addr.saturating_add(sh.sh_size),
                    file_offset: sh.sh_offset as usize,
                    raw_size: sh.sh_size as usize,
                })
                .collect();

            let mut symbols = Vec::new();
            for sym in &elf.syms {
                if sym.st_value != 0 {
                    if let Some(name) = elf.strtab.get_at(sym.st_name) {
                        if !name.is_empty() {
                            symbols.push((name.to_string(), sym.st_value));
                        }
                    }
                }
            }
            for sym in &elf.dynsyms {
                if sym.st_value != 0 {
                    if let Some(name) = elf.dynstrtab.get_at(sym.st_name) {
                        if !name.is_empty() {
                            symbols.push((name.to_string(), sym.st_value));
                        }
                    }
                }
            }

            Ok(BinaryContext {
                format: if elf.is_64 {
                    "ELF (64-bit)"
                } else {
                    "ELF (32-bit)"
                },
                arch,
                entry_va: elf.entry,
                sections,
                symbols,
            })
        }

        other => Err(format!("Chi ho tro PE va ELF (phat hien: {other:?})").into()),
    }
}

// =========================================================================
// 2. [M] GIẢI MÃ CHUỖI THAM CHIẾU RIP-RELATIVE TRÊN X86_64
//    Ví dụ: `lea rcx, [rip + 0x12a4]` -> tính VA = next_rip + 0x12a4 -> đọc chuỗi ASCII
// =========================================================================
fn extract_rip_relative_string(
    ctx: &BinaryContext,
    bytes: &[u8],
    insn_addr: u64,
    insn_len: usize,
    op_str: &str,
) -> Option<String> {
    let start = op_str.find("[rip ")?;
    let rest = &op_str[start + 5..];
    let end = rest.find(']')?;
    let expr = rest[..end].trim(); // vd: "+ 0x12a4" hoặc "- 0x40"

    let (is_add, num_str) = if let Some(s) = expr.strip_prefix('+') {
        (true, s.trim())
    } else if let Some(s) = expr.strip_prefix('-') {
        (false, s.trim())
    } else {
        return None;
    };

    let disp = if let Some(hex) = num_str.strip_prefix("0x") {
        u64::from_str_radix(hex, 16).ok()?
    } else {
        num_str.parse::<u64>().ok()?
    };

    let next_rip = insn_addr.wrapping_add(insn_len as u64);
    let target_va = if is_add {
        next_rip.wrapping_add(disp)
    } else {
        next_rip.wrapping_sub(disp)
    };

    let (_, file_off, remain) = ctx.va_to_file_offset(target_va)?;
    let slice = bytes.get(file_off..file_off + remain.min(64))?;

    // Đọc chuỗi ASCII in được kết thúc bằng byte NUL (0x00)
    let mut chars = Vec::new();
    for &b in slice {
        if b == 0 {
            break;
        }
        if (0x20..=0x7e).contains(&b) {
            chars.push(b);
        } else {
            return None;
        }
    }

    if chars.len() >= 4 {
        Some(String::from_utf8_lossy(&chars).into_owned())
    } else {
        None
    }
}

fn build_capstone(arch: TargetArch) -> Result<Capstone, capstone::Error> {
    match arch {
        TargetArch::X86_64 => Capstone::new()
            .x86()
            .mode(arch::x86::ArchMode::Mode64)
            .syntax(arch::x86::ArchSyntax::Intel)
            .detail(false)
            .build(),
        TargetArch::X86_32 => Capstone::new()
            .x86()
            .mode(arch::x86::ArchMode::Mode32)
            .syntax(arch::x86::ArchSyntax::Intel)
            .detail(false)
            .build(),
        TargetArch::Arm64 => Capstone::new()
            .arm64()
            .mode(arch::arm64::ArchMode::Arm)
            .detail(false)
            .build(),
    }
}

fn classify_insn(mnemonic: &str, op_str: &str) -> &'static str {
    let m = mnemonic.to_ascii_lowercase();
    if matches!(m.as_str(), "call" | "bl" | "blr") {
        "[CALL]"
    } else if matches!(m.as_str(), "syscall" | "sysenter" | "svc")
        || (m == "int" && op_str.contains("0x80"))
    {
        "[SYSCALL]"
    } else if matches!(m.as_str(), "ret" | "retn" | "jmp" | "b" | "br") {
        "[FLOW]"
    } else {
        ""
    }
}

fn format_hex_bytes(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .join(" ")
}

fn parse_u64_auto(s: &str) -> Result<u64, Box<dyn Error>> {
    if let Some(hex) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        Ok(u64::from_str_radix(hex, 16)?)
    } else {
        Ok(s.parse::<u64>()?)
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() || args[0] == "--help" {
        println!(
            "capstone-disasm-cli v2 - Disassembler PE/ELF + --symbol + --offset + RIP Strings"
        );
        println!("Cach dung:");
        println!("  cargo run -- <file_binary> [so_lenh] [--symbol <ten>] [--offset <0x...>]");
        println!("Vi du:");
        println!("  cargo run -- C:\\Windows\\System32\\notepad.exe 30");
        println!("  cargo run -- C:\\Windows\\System32\\kernel32.dll 20 --symbol CreateFileW");
        println!("  cargo run -- .\\target\\debug\\capstone-disasm-cli.exe 25 --offset 0x1000");
        return Ok(());
    }

    let mut target_file: Option<String> = None;
    let mut count: usize = 30;
    let mut symbol_arg: Option<String> = None;
    let mut offset_arg: Option<usize> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--symbol" => {
                i += 1;
                symbol_arg = Some(args.get(i).ok_or("Thieu ten symbol sau --symbol")?.clone());
            }
            "--offset" => {
                i += 1;
                let raw = args.get(i).ok_or("Thieu gia tri sau --offset")?;
                offset_arg = Some(parse_u64_auto(raw)? as usize);
            }
            val => {
                if target_file.is_none() {
                    target_file = Some(val.to_string());
                } else if let Ok(n) = val.parse::<usize>() {
                    count = n.clamp(1, 500);
                }
            }
        }
        i += 1;
    }

    let target = target_file.ok_or("Thieu duong dan tep binary")?;
    let path = Path::new(&target);
    let bytes = fs::read(path)?;
    let ctx = parse_binary_context(&bytes)?;

    // Xác định điểm bắt đầu tháo gỡ theo thứ tự ưu tiên: --symbol -> --offset -> Entry Point
    let (label, start_va, file_offset, max_len) = if let Some(sym_name) = symbol_arg {
        let (matched_name, sym_va) = ctx
            .symbols
            .iter()
            .find(|(n, _)| n == &sym_name)
            .or_else(|| ctx.symbols.iter().find(|(n, _)| n.contains(&sym_name)))
            .ok_or_else(|| format!("Khong tim thay symbol/export '{sym_name}' trong tep"))?;
        let (sec, off, rem) = ctx
            .va_to_file_offset(*sym_va)
            .ok_or("Dia chi symbol khong nam trong section hop le")?;
        (
            format!("symbol '{matched_name}' ({sec})"),
            *sym_va,
            off,
            rem,
        )
    } else if let Some(off) = offset_arg {
        if let Some((sec, va, rem)) = ctx.offset_to_va(off) {
            (format!("offset 0x{off:x} ({sec})"), va, off, rem)
        } else {
            let rem = bytes.len().saturating_sub(off);
            (format!("raw offset 0x{off:x}"), off as u64, off, rem)
        }
    } else {
        let (sec, off, rem) = ctx
            .va_to_file_offset(ctx.entry_va)
            .ok_or("Khong tim thay section chua Entry Point")?;
        (format!("Entry Point ({sec})"), ctx.entry_va, off, rem)
    };

    let read_len = max_len.min(count * 15);
    let code = bytes
        .get(file_offset..file_offset.saturating_add(read_len))
        .ok_or("File offset vuot qua kich thuoc tep")?;

    let cs = build_capstone(ctx.arch)?;
    let insns = cs.disasm_count(code, start_va, count)?;

    println!("================ CAPSTONE DISASSEMBLER v2 ================");
    println!("File        : {}", path.display());
    println!("Format/Arch : {} | {:?}", ctx.format, ctx.arch);
    println!("Target      : {label} @ 0x{start_va:016x} (file offset 0x{file_offset:x})");
    println!("Instructions: {} lenh", insns.len());
    println!("----------------------------------------------------------");

    let mut calls = 0usize;
    let mut syscalls = 0usize;
    let mut str_refs = 0usize;

    for insn in insns.iter() {
        let mnem = insn.mnemonic().unwrap_or("???");
        let ops = insn.op_str().unwrap_or("");
        let tag = classify_insn(mnem, ops);
        if tag == "[CALL]" {
            calls += 1;
        } else if tag == "[SYSCALL]" {
            syscalls += 1;
        }

        let str_hint = if matches!(ctx.arch, TargetArch::X86_64) {
            extract_rip_relative_string(&ctx, &bytes, insn.address(), insn.bytes().len(), ops)
        } else {
            None
        };

        if let Some(s) = str_hint {
            str_refs += 1;
            println!(
                "  0x{:016x} | {:<24} | {:<8} {:<26} {} ; str: \"{}\"",
                insn.address(),
                format_hex_bytes(insn.bytes()),
                mnem,
                ops,
                tag,
                s
            );
        } else {
            println!(
                "  0x{:016x} | {:<24} | {:<8} {:<26} {}",
                insn.address(),
                format_hex_bytes(insn.bytes()),
                mnem,
                ops,
                tag
            );
        }
    }

    println!("----------------------------------------------------------");
    println!("[THONG KE] CALL={calls} | SYSCALL/SVC={syscalls} | RIP_STRINGS={str_refs}");
    println!("==========================================================");
    Ok(())
}

// 2. Chạy và kiểm chứng trên PowerShell
// # 1. Tháo gỡ theo tên Export Symbol trực tiếp trên DLL hệ thống của Windows
// cargo run -- C:\Windows\System32\kernel32.dll 20 --symbol CreateFileW

// # 2. Tháo gỡ tại Entry Point của notepad.exe (quan sát các nhãn [CALL], [FLOW] và chuỗi RIP-relative nếu có)
// cargo run -- C:\Windows\System32\notepad.exe 35

// # 3. Tháo gỡ tại một file offset bất kỳ của chính binary vừa biên dịch
// cargo run -- .\target\debug\capstone-disasm-cli.exe 20 --offset 0x1000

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

struct CodeSlice {
    format: &'static str,
    arch: TargetArch,
    entry_va: u64,
    file_offset: usize,
    section_name: String,
    max_len: usize,
}

// =========================================================================
// 1. ĐỊNH VỊ ENTRY POINT -> FILE OFFSET CHO PE & ELF
// =========================================================================
fn locate_entry_point(bytes: &[u8]) -> Result<CodeSlice, Box<dyn Error>> {
    match Object::parse(bytes)? {
        Object::PE(pe) => {
            let arch = if pe.is_64 {
                TargetArch::X86_64
            } else {
                TargetArch::X86_32
            };
            let entry_rva = pe.entry as u32;
            let image_base = pe.image_base as u64;

            for sec in &pe.sections {
                let sec_va = sec.virtual_address;
                let sec_span = sec.virtual_size.max(sec.size_of_raw_data);
                if entry_rva >= sec_va && entry_rva < sec_va.saturating_add(sec_span) {
                    let delta = (entry_rva - sec_va) as usize;
                    let file_offset = (sec.pointer_to_raw_data as usize).saturating_add(delta);
                    let remaining = (sec.size_of_raw_data as usize).saturating_sub(delta);
                    return Ok(CodeSlice {
                        format: if pe.is_64 {
                            "PE32+ (64-bit)"
                        } else {
                            "PE32 (32-bit)"
                        },
                        arch,
                        entry_va: image_base.saturating_add(entry_rva as u64),
                        file_offset,
                        section_name: sec.name().unwrap_or("<unknown>").to_string(),
                        max_len: remaining,
                    });
                }
            }
            Err("Khong tim thay section chua Entry Point trong tep PE".into())
        }

        Object::Elf(elf) => {
            let arch = match elf.header.e_machine {
                EM_X86_64 => TargetArch::X86_64,
                EM_386 => TargetArch::X86_32,
                EM_AARCH64 => TargetArch::Arm64,
                other => return Err(format!("Kien truc ELF chua ho tro: e_machine={other}").into()),
            };
            let entry_va = elf.entry;

            for sh in &elf.section_headers {
                if sh.sh_size == 0 {
                    continue;
                }
                if entry_va >= sh.sh_addr && entry_va < sh.sh_addr.saturating_add(sh.sh_size) {
                    let delta = (entry_va - sh.sh_addr) as usize;
                    let file_offset = (sh.sh_offset as usize).saturating_add(delta);
                    let remaining = (sh.sh_size as usize).saturating_sub(delta);
                    let sec_name = elf.shdr_strtab.get_at(sh.sh_name).unwrap_or("<unknown>");
                    return Ok(CodeSlice {
                        format: if elf.is_64 {
                            "ELF (64-bit)"
                        } else {
                            "ELF (32-bit)"
                        },
                        arch,
                        entry_va,
                        file_offset,
                        section_name: sec_name.to_string(),
                        max_len: remaining,
                    });
                }
            }
            Err("Khong tim thay section chua Entry Point trong tep ELF".into())
        }

        other => Err(format!("Chi ho tro PE va ELF (phat hien: {other:?})").into()),
    }
}

// =========================================================================
// 2. KHỞI TẠO CAPSTONE ENGINE & GẮN NHÃN LỆNH QUAN TRỌNG
// =========================================================================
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

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = env::args().skip(1).collect();
    let Some(target) = args.first() else {
        println!("capstone-disasm-cli - Thao go ma may PE/ELF (x86_64 / x86 / ARM64)");
        println!("Cach dung: cargo run -- <file_binary> [so_lenh_mac_dinh_30]");
        println!("Vi du    : cargo run -- C:\\Windows\\System32\\notepad.exe 25");
        return Ok(());
    };

    let count: usize = args
        .get(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(30)
        .clamp(1, 500);

    let path = Path::new(target);
    let bytes = fs::read(path)?;
    let slice = locate_entry_point(&bytes)?;

    // Đọc tối đa count * 15 byte (độ dài tối đa 1 lệnh x86 là 15 byte)
    let read_len = slice.max_len.min(count * 15);
    let code = bytes
        .get(slice.file_offset..slice.file_offset.saturating_add(read_len))
        .ok_or("File offset cua Entry Point vuot qua kich thuoc tep")?;

    let cs = build_capstone(slice.arch)?;
    let insns = cs.disasm_count(code, slice.entry_va, count)?;

    println!("================ CAPSTONE DISASSEMBLER ================");
    println!("File        : {}", path.display());
    println!("Format/Arch : {} | {:?}", slice.format, slice.arch);
    println!(
        "Entry Point : 0x{:016x} (section '{}', offset 0x{:x})",
        slice.entry_va, slice.section_name, slice.file_offset
    );
    println!("Instructions: {} lenh dau tien", insns.len());
    println!("-------------------------------------------------------");

    let mut calls = 0usize;
    let mut syscalls = 0usize;

    for insn in insns.iter() {
        let mnem = insn.mnemonic().unwrap_or("???");
        let ops = insn.op_str().unwrap_or("");
        let tag = classify_insn(mnem, ops);
        if tag == "[CALL]" {
            calls += 1;
        } else if tag == "[SYSCALL]" {
            syscalls += 1;
        }

        println!(
            "  0x{:016x} | {:<24} | {:<8} {:<26} {}",
            insn.address(),
            format_hex_bytes(insn.bytes()),
            mnem,
            ops,
            tag
        );
    }

    println!("-------------------------------------------------------");
    println!("[THONG KE] CALL={calls} | SYSCALL/SVC={syscalls}");
    println!("=======================================================");
    Ok(())
}

// 4. Chạy và kiểm chứng trên PowerShell
// # 1. Tháo gỡ 25 lệnh đầu tiên tại Entry Point của chính file vừa biên dịch
// cargo run -- .\target\debug\capstone-disasm-cli.exe 25

// # 2. Tháo gỡ Entry Point của notepad.exe (Windows 64-bit PE)
// cargo run -- C:\Windows\System32\notepad.exe 25

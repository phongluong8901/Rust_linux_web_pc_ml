use std::env;
use std::error::Error;
use std::ffi::{c_void, OsStr};
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{
    LocalFree, ERROR_SUCCESS, GENERIC_ALL, GENERIC_WRITE, HLOCAL,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, GetNamedSecurityInfoW, SE_FILE_OBJECT,
};
use windows_sys::Win32::Security::{
    GetAce, ACCESS_ALLOWED_ACE, ACCESS_ALLOWED_ACE_TYPE, ACE_HEADER, ACL,
    DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, WRITE_DAC, WRITE_OWNER,
};
use windows_sys::Win32::Storage::FileSystem::{FILE_APPEND_DATA, FILE_WRITE_DATA};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegEnumKeyExW, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_LOCAL_MACHINE,
    KEY_READ, REG_EXPAND_SZ, REG_SZ,
};

// Nhóm SID quyền thấp: nếu có quyền ghi vào binary/thư mục dịch vụ -> rủi ro leo thang đặc quyền
const LOW_PRIV_SIDS: &[(&str, &str)] = &[
    ("S-1-1-0", "Everyone"),
    ("S-1-5-11", "Authenticated Users"),
    ("S-1-5-32-545", "BUILTIN\\Users"),
];

// Mặt nạ bit của các quyền ghi / sửa / thay đổi ACL nguy hiểm
const DANGEROUS_WRITE_MASK: u32 =
    FILE_WRITE_DATA | FILE_APPEND_DATA | WRITE_DAC | WRITE_OWNER | GENERIC_WRITE | GENERIC_ALL;

#[derive(Debug)]
struct AuditFinding {
    severity: &'static str,
    rule_id: &'static str,
    target: String,
    detail: String,
}

fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(Some(0)).collect()
}

fn describe_mask(mask: u32) -> String {
    let mut perms = Vec::new();
    if mask & GENERIC_ALL != 0 {
        perms.push("GENERIC_ALL");
    }
    if mask & GENERIC_WRITE != 0 {
        perms.push("GENERIC_WRITE");
    }
    if mask & FILE_WRITE_DATA != 0 {
        perms.push("FILE_WRITE_DATA");
    }
    if mask & FILE_APPEND_DATA != 0 {
        perms.push("FILE_APPEND_DATA");
    }
    if mask & WRITE_DAC != 0 {
        perms.push("WRITE_DAC");
    }
    if mask & WRITE_OWNER != 0 {
        perms.push("WRITE_OWNER");
    }
    perms.join("|")
}

// =========================================================================
// 1. KIỂM TOÁN QUYỀN NTFS DACL CỦA 1 TỆP HOẶC THƯ MỤC (WIN32 API)
// =========================================================================
fn audit_path_acl(path: &str) -> Vec<AuditFinding> {
    let mut findings = Vec::new();
    let wide_path = to_wide(path);

    let mut dacl: *mut ACL = null_mut();
    let mut sd: PSECURITY_DESCRIPTOR = null_mut();

    unsafe {
        let status = GetNamedSecurityInfoW(
            wide_path.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            null_mut(),
            null_mut(),
            &mut dacl,
            null_mut(),
            &mut sd,
        );

        if status != ERROR_SUCCESS || dacl.is_null() {
            if !sd.is_null() {
                LocalFree(sd as HLOCAL);
            }
            return findings;
        }

        let ace_count = (*dacl).AceCount as u32;
        for i in 0..ace_count {
            let mut ace_ptr: *mut c_void = null_mut();
            if GetAce(dacl, i, &mut ace_ptr) == 0 || ace_ptr.is_null() {
                continue;
            }

            let header = &*(ace_ptr as *const ACE_HEADER);
            if header.AceType != ACCESS_ALLOWED_ACE_TYPE as u8 {
                continue;
            }

            let ace = &*(ace_ptr as *const ACCESS_ALLOWED_ACE);
            if ace.Mask & DANGEROUS_WRITE_MASK == 0 {
                continue;
            }

            // Chuyển SID nhị phân trong ACE sang chuỗi "S-1-..." để đối chiếu
            let sid_ptr = &ace.SidStart as *const u32 as PSID;
            let mut sid_wstr: *mut u16 = null_mut();
            if ConvertSidToStringSidW(sid_ptr, &mut sid_wstr) != 0 && !sid_wstr.is_null() {
                let mut len = 0usize;
                while *sid_wstr.add(len) != 0 {
                    len += 1;
                }
                let sid_str = String::from_utf16_lossy(std::slice::from_raw_parts(sid_wstr, len));
                LocalFree(sid_wstr as HLOCAL);

                if let Some((_, group_name)) = LOW_PRIV_SIDS.iter().find(|(s, _)| *s == sid_str) {
                    findings.push(AuditFinding {
                        severity: "HIGH",
                        rule_id: "ACL-WRITE-01",
                        target: path.to_string(),
                        detail: format!(
                            "Nhom quyen thap '{group_name}' ({sid_str}) co quyen ghi/sua: {}",
                            describe_mask(ace.Mask)
                        ),
                    });
                }
            }
        }

        if !sd.is_null() {
            LocalFree(sd as HLOCAL);
        }
    }

    findings
}

// =========================================================================
// 2. QUÉT WINDOWS SERVICES REGISTRY: UNQUOTED SERVICE PATH + BINARY ACL
// =========================================================================
fn read_reg_string(hkey: HKEY, value_name: &str) -> Option<String> {
    let wide_name = to_wide(value_name);
    let mut reg_type: u32 = 0;
    let mut buf_size: u32 = 0;

    unsafe {
        if RegQueryValueExW(
            hkey,
            wide_name.as_ptr(),
            null(),
            &mut reg_type,
            null_mut(),
            &mut buf_size,
        ) != ERROR_SUCCESS
            || (reg_type != REG_SZ && reg_type != REG_EXPAND_SZ)
            || buf_size < 2
        {
            return None;
        }

        let mut buf = vec![0u16; (buf_size as usize) / 2];
        if RegQueryValueExW(
            hkey,
            wide_name.as_ptr(),
            null(),
            &mut reg_type,
            buf.as_mut_ptr() as *mut u8,
            &mut buf_size,
        ) != ERROR_SUCCESS
        {
            return None;
        }

        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Some(String::from_utf16_lossy(&buf[..len]))
    }
}

// Kiểm tra ImagePath có bị lỗi Unquoted Service Path hay không
fn is_unquoted_service_path(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.starts_with('"') {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    // Bỏ qua driver nhân hệ thống (\SystemRoot\...)
    if lower.starts_with(r"\systemroot\") || lower.starts_with(r"system32\") {
        return false;
    }
    // Tách phần đường dẫn trước ".exe" để xem bản thân đường dẫn binary có chứa khoảng trắng không
    if let Some(exe_idx) = lower.find(".exe") {
        let exe_part = &trimmed[..exe_idx + 4];
        return exe_part.contains(' ');
    }
    false
}

// Trích xuất đường dẫn tệp .exe để kiểm tra tiếp quyền NTFS ACL
fn extract_exe_path(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let candidate = if let Some(rest) = trimmed.strip_prefix('"') {
        rest.split('"').next()?.to_string()
    } else {
        let lower = trimmed.to_ascii_lowercase();
        if let Some(idx) = lower.find(".exe") {
            trimmed[..idx + 4].to_string()
        } else {
            return None;
        }
    };

    // Mở rộng biến môi trường %SystemRoot% cơ bản
    let expanded = candidate
        .replace("%SystemRoot%", r"C:\Windows")
        .replace("%systemroot%", r"C:\Windows");
    if Path::new(&expanded).exists() {
        Some(expanded)
    } else {
        None
    }
}

fn audit_windows_services() -> Result<(usize, Vec<AuditFinding>), Box<dyn Error>> {
    let subkey = to_wide(r"SYSTEM\CurrentControlSet\Services");
    let mut root_key: HKEY = null_mut();

    unsafe {
        if RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            subkey.as_ptr(),
            0,
            KEY_READ,
            &mut root_key,
        ) != ERROR_SUCCESS
        {
            return Err("Khong mo duoc HKLM\\SYSTEM\\CurrentControlSet\\Services".into());
        }
    }

    let mut findings = Vec::new();
    let mut svc_count = 0usize;
    let mut index: u32 = 0;

    loop {
        let mut name_buf = [0u16; 256];
        let mut name_len = name_buf.len() as u32;

        let res = unsafe {
            RegEnumKeyExW(
                root_key,
                index,
                name_buf.as_mut_ptr(),
                &mut name_len,
                null(),
                null_mut(),
                null_mut(),
                null_mut(),
            )
        };
        if res != ERROR_SUCCESS {
            break;
        }
        index += 1;

        let svc_name = String::from_utf16_lossy(&name_buf[..name_len as usize]);
        let mut svc_key: HKEY = null_mut();
        let opened =
            unsafe { RegOpenKeyExW(root_key, name_buf.as_ptr(), 0, KEY_READ, &mut svc_key) };
        if opened != ERROR_SUCCESS {
            continue;
        }

        if let Some(image_path) = read_reg_string(svc_key, "ImagePath") {
            svc_count += 1;

            // 1. Kiểm tra Unquoted Service Path
            if is_unquoted_service_path(&image_path) {
                findings.push(AuditFinding {
                    severity: "HIGH",
                    rule_id: "SVC-UNQUOTED-01",
                    target: format!("Service:{svc_name}"),
                    detail: format!("Unquoted Service Path chua khoang trang: {image_path}"),
                });
            }

            // 2. Kiểm tra chéo quyền NTFS ACL trên file binary của dịch vụ
            if let Some(exe_path) = extract_exe_path(&image_path) {
                for mut f in audit_path_acl(&exe_path) {
                    f.target = format!("Service:{svc_name} -> {}", f.target);
                    findings.push(f);
                }
            }
        }

        unsafe {
            RegCloseKey(svc_key);
        }
    }

    unsafe {
        RegCloseKey(root_key);
    }

    Ok((svc_count, findings))
}

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = env::args().skip(1).collect();
    let cmd = args.first().map(String::as_str).unwrap_or("help");

    match cmd {
        "acl" => {
            let path = args
                .get(1)
                .ok_or("Cach dung: cargo run -- acl <duong_dan_tep_hoac_thu_muc>")?;
            let findings = audit_path_acl(path);
            println!("================ NTFS ACL AUDIT ================");
            println!("Target: {path}");
            if findings.is_empty() {
                println!("[PASS] Khong phat hien nhom quyen thap nao co quyen ghi/sua.");
            } else {
                for f in &findings {
                    println!(
                        "  [{}][{}] {} | {}",
                        f.severity, f.rule_id, f.target, f.detail
                    );
                }
            }
            println!("================================================");
        }
        "services" => {
            let (total, findings) = audit_windows_services()?;
            println!("============= WINDOWS SERVICES HARDENING AUDIT =============");
            println!("Tong so dich vu da quet: {total}");
            println!("------------------------------------------------------------");
            if findings.is_empty() {
                println!("[PASS] Khong phat hien Unquoted Service Path hoac ACL yeu.");
            } else {
                for f in &findings {
                    println!("  [{}][{}] {}", f.severity, f.rule_id, f.target);
                    println!("     -> {}", f.detail);
                }
                println!(
                    "\n[TONG KET] Phat hien {} van de can hardening.",
                    findings.len()
                );
            }
            println!("============================================================");
        }
        _ => {
            println!("win-acl-hardening-audit - Ra soat quyen NTFS ACL & Windows Services");
            println!("Cach dung:");
            println!("  1) Quet ACL 1 tep/thu muc : cargo run -- acl <duong_dan>");
            println!("  2) Quet toan bo Services  : cargo run -- services");
        }
    }
    Ok(())
}

// 4. Chạy và kiểm chứng trên PowerShell
// # 1. Quét toàn bộ Windows Services trên máy hiện tại (Unquoted Service Path + Binary ACL)
// cargo run -- services

// # 2. Kiểm tra quyền ACL trên thư mục hệ thống (an toàn -> PASS) vs thư mục công cộng (C:\Users\Public -> HIGH)
// cargo run -- acl C:\Windows\System32\notepad.exe
// cargo run -- acl C:\Users\Public

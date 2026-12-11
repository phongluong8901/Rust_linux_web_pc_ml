// Sang Bước 2 của sys-macro: Kịch bản Macro có cấu trúc (macros.json) + Đo RAM thực tế (Working Set) qua Windows API.

// Điểm mới ở Bước 2:
// Kịch bản JSON (serde + serde_json): Tách logic macro ra khỏi code bằng file macros.json (hỗ trợ Delay, MoveMouse, Click, TypeText, KeyClick, SetClipboard, TypeClipboard). Nếu chưa có file, chương trình tự sinh macros.json mẫu với 2 phím tắt F8 và F9.

// Chống chạy chồng chéo (AtomicBool): Khóa nhẹ để nếu bấm nhầm phím tắt 2 lần liên tiếp thì 2 kịch bản không đè chuột/phím lên nhau.

// Đo RAM trực tiếp bằng Windows FFI (K32GetProcessMemoryInfo): Không cần thêm crate nặng, gọi thẳng kernel32.dll để đọc Working Set (MB) — kiểm chứng mục tiêu chạy ngầm dưới 5MB RAM khi build --release.

use arboard::Clipboard;
use enigo::{Button, Coordinate, Direction, Enigo, Key, Keyboard, Mouse, Settings};
use rdev::{listen, Event, EventType, Key as RKey};
use serde::{Deserialize, Serialize}; // [MỚI] Đọc/ghi kịch bản macro từ file JSON
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

const MACRO_FILE: &str = "macros.json";

// =========================================================================
// KHỐI 1 [MỚI]: ĐO RAM THỰC TẾ (WORKING SET) QUA WINDOWS API FFI (0 CRATE PHỤ)
// =========================================================================
#[cfg(windows)]
fn get_memory_usage_mb() -> f64 {
    #[repr(C)]
    struct ProcessMemoryCounters {
        cb: u32,
        page_fault_count: u32,
        peak_working_set_size: usize,
        working_set_size: usize,
        quota_peak_paged_pool_usage: usize,
        quota_paged_pool_usage: usize,
        quota_peak_non_paged_pool_usage: usize,
        quota_non_paged_pool_usage: usize,
        pagefile_usage: usize,
        peak_pagefile_usage: usize,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> *mut std::ffi::c_void;
        fn K32GetProcessMemoryInfo(
            process: *mut std::ffi::c_void,
            ppsmem_counters: *mut ProcessMemoryCounters,
            cb: u32,
        ) -> i32;
    }

    let mut counters = std::mem::MaybeUninit::<ProcessMemoryCounters>::zeroed();
    let cb = std::mem::size_of::<ProcessMemoryCounters>() as u32;
    unsafe {
        let ptr = counters.as_mut_ptr();
        (*ptr).cb = cb;
        if K32GetProcessMemoryInfo(GetCurrentProcess(), ptr, cb) != 0 {
            let c = counters.assume_init();
            return c.working_set_size as f64 / (1024.0 * 1024.0);
        }
    }
    0.0
}

#[cfg(not(windows))]
fn get_memory_usage_mb() -> f64 {
    0.0
}

// =========================================================================
// KHỐI 2 [MỚI]: ĐỊNH NGHĨA CẤU TRÚC KỊCH BẢN MACRO (JSON)
// =========================================================================
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type")]
enum MacroAction {
    Delay { ms: u64 },
    MoveMouse { x: i32, y: i32, relative: bool },
    Click { button: String }, // "left" | "right"
    TypeText { text: String },
    KeyClick { key: String }, // "enter" | "tab" | "backspace"
    SetClipboard { text: String },
    TypeClipboard,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct MacroScript {
    name: String,
    hotkey: String, // "F8", "F9", ...
    actions: Vec<MacroAction>,
}

// Tự tạo file `macros.json` mẫu nếu chưa tồn tại
fn load_or_create_macros() -> Vec<MacroScript> {
    if !Path::new(MACRO_FILE).exists() {
        let defaults = vec![
            MacroScript {
                name: "Go Clipboard + Chu ky".to_string(),
                hotkey: "F8".to_string(),
                actions: vec![
                    MacroAction::Delay { ms: 80 },
                    MacroAction::TypeClipboard,
                    MacroAction::KeyClick {
                        key: "enter".to_string(),
                    },
                    MacroAction::TypeText {
                        text: "--- Sent by sys-macro ---".to_string(),
                    },
                    MacroAction::KeyClick {
                        key: "enter".to_string(),
                    },
                ],
            },
            MacroScript {
                name: "Ghi nhanh mau bao cao vao Clipboard".to_string(),
                hotkey: "F9".to_string(),
                actions: vec![
                    MacroAction::SetClipboard {
                        text: "[Status] Build OK | All tests passed.".to_string(),
                    },
                    MacroAction::MoveMouse {
                        x: 10,
                        y: 0,
                        relative: true,
                    },
                    MacroAction::Delay { ms: 50 },
                    MacroAction::MoveMouse {
                        x: -10,
                        y: 0,
                        relative: true,
                    },
                ],
            },
        ];

        let json = serde_json::to_string_pretty(&defaults).expect("Loi serialize JSON");
        fs::write(MACRO_FILE, json).expect("Khong ghi duoc macros.json");
        println!("[Config] Da tao file mau '{}'.", MACRO_FILE);
        return defaults;
    }

    let content = fs::read_to_string(MACRO_FILE).expect("Khong doc duoc macros.json");
    serde_json::from_str(&content).expect("File macros.json sai cu phap JSON")
}

// =========================================================================
// KHỐI 3 [CẬP NHẬT]: BỘ THỰC THI KỊCH BẢN (EXECUTION ENGINE)
// =========================================================================
fn execute_script(script: &MacroScript) {
    println!(
        "[Macro] Bat dau: '{}' ({} buoc)",
        script.name,
        script.actions.len()
    );

    let Ok(mut enigo) = Enigo::new(&Settings::default()) else {
        eprintln!("[Macro] Khong khoi tao duoc Enigo.");
        return;
    };

    for action in &script.actions {
        match action {
            MacroAction::Delay { ms } => {
                thread::sleep(Duration::from_millis(*ms));
            }
            MacroAction::MoveMouse { x, y, relative } => {
                let coord = if *relative {
                    Coordinate::Rel
                } else {
                    Coordinate::Abs
                };
                let _ = enigo.move_mouse(*x, *y, coord);
            }
            MacroAction::Click { button } => {
                let btn = match button.to_lowercase().as_str() {
                    "right" => Button::Right,
                    _ => Button::Left,
                };
                let _ = enigo.button(btn, Direction::Click);
            }
            MacroAction::TypeText { text } => {
                let _ = enigo.text(text);
            }
            MacroAction::KeyClick { key } => {
                let k = match key.to_lowercase().as_str() {
                    "enter" | "return" => Some(Key::Return),
                    "tab" => Some(Key::Tab),
                    "backspace" => Some(Key::Backspace),
                    _ => None,
                };
                if let Some(key_code) = k {
                    let _ = enigo.key(key_code, Direction::Click);
                }
            }
            MacroAction::SetClipboard { text } => {
                if let Ok(mut cb) = Clipboard::new() {
                    let _ = cb.set_text(text.clone());
                }
            }
            MacroAction::TypeClipboard => {
                if let Ok(text) = Clipboard::new().and_then(|mut cb| cb.get_text()) {
                    for line in text.lines() {
                        let _ = enigo.text(line);
                        let _ = enigo.key(Key::Return, Direction::Click);
                        thread::sleep(Duration::from_millis(15));
                    }
                }
            }
        }
    }

    println!(
        "[Macro] Xong '{}' | RAM hien tai: {:.2} MB",
        script.name,
        get_memory_usage_mb()
    );
}

fn key_to_name(key: RKey) -> Option<&'static str> {
    match key {
        RKey::F8 => Some("F8"),
        RKey::F9 => Some("F9"),
        RKey::F10 => Some("F10"),
        _ => None,
    }
}

// =========================================================================
// KHỐI 4: MAIN — NẠP KỊCH BẢN & LẮNG NGHE GLOBAL HOTKEY
// =========================================================================
fn main() {
    let scripts = Arc::new(load_or_create_macros());
    let busy = Arc::new(AtomicBool::new(false));

    println!(
        "[sys-macro] Da nap {} kich ban | RAM khoi dong: {:.2} MB",
        scripts.len(),
        get_memory_usage_mb()
    );
    for s in scripts.iter() {
        println!("  - Nhan [{}] : {}", s.hotkey, s.name);
    }
    println!("  - Nhan [Esc] : Thoat chuong trinh\n");

    let scripts_cb = Arc::clone(&scripts);
    let busy_cb = Arc::clone(&busy);

    let callback = move |event: Event| {
        if let EventType::KeyPress(key) = event.event_type {
            if key == RKey::Escape {
                println!(
                    "\n[sys-macro] Thoat | RAM cuoi: {:.2} MB",
                    get_memory_usage_mb()
                );
                std::process::exit(0);
            }

            if let Some(key_name) = key_to_name(key) {
                if let Some(script) = scripts_cb
                    .iter()
                    .find(|s| s.hotkey.eq_ignore_ascii_case(key_name))
                    .cloned()
                {
                    // Chống chạy chồng chéo nếu đang có macro khác chạy
                    if busy_cb
                        .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
                        .is_err()
                    {
                        println!("[Macro] Dang chay kich ban khac, bo qua [{}].", key_name);
                        return;
                    }

                    let busy_done = Arc::clone(&busy_cb);
                    thread::spawn(move || {
                        execute_script(&script);
                        busy_done.store(false, Ordering::Release);
                    });
                }
            }
        }
    };

    if let Err(error) = listen(callback) {
        eprintln!("[rdev] Loi lang nghe su kien OS: {:?}", error);
    }
}

// Chạy thử Bước 2 (chạy --release để đo đúng mức RAM thật):
// PowerShell

// cargo run --release
// Xem dòng RAM khoi dong: ... MB ngay khi chạy.

// Bấm F9 để ghi mẫu báo cáo vào Clipboard, sau đó click vào Notepad và bấm F8 để xem nó tự gõ nội dung Clipboard kèm chữ ký --- Sent by sys-macro ---.

// Mở file macros.json vừa tự tạo để xem cấu trúc kịch bản.

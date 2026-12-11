// Sang Bước 3 của sys-macro: Bắt tổ hợp phím (Ctrl+Shift+1, Alt+F8...) & Hot-Reload macros.json không cần tắt app.

// Điểm mới ở Bước 3:
// Theo dõi phím bổ trợ (ModifierState): Bắt cả KeyPress và KeyRelease của Ctrl, Shift, Alt để ghép thành chuỗi tổ hợp chuẩn (ví dụ "Ctrl+Shift+1", "F8"), tránh bấm nhầm phím đơn.

// Hot-Reload macros.json (0 crate phụ): Một luồng nền kiểm tra modified() của file macros.json mỗi 500ms và cập nhật nóng qua Arc<RwLock<Vec<MacroScript>>>. Nếu bạn đang sửa dở làm sai cú pháp JSON, app sẽ báo cảnh báo và giữ nguyên kịch bản cũ chứ không crash.

use arboard::Clipboard;
use enigo::{Button, Coordinate, Direction, Enigo, Key, Keyboard, Mouse, Settings};
use rdev::{listen, Event, EventType, Key as RKey};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock}; // [MỚI] RwLock cho phép nhiều luồng đọc kịch bản & hot-reload an toàn
use std::thread;
use std::time::{Duration, SystemTime};

const MACRO_FILE: &str = "macros.json";

// =========================================================================
// KHỐI 1: ĐO RAM THỰC TẾ (WORKING SET) QUA WINDOWS API FFI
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
// KHỐI 2: CẤU TRÚC KỊCH BẢN & BỘ THEO DÕI TỔ HỢP PHÍM (MODIFIERS)
// =========================================================================
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type")]
enum MacroAction {
    Delay { ms: u64 },
    MoveMouse { x: i32, y: i32, relative: bool },
    Click { button: String },
    TypeText { text: String },
    KeyClick { key: String },
    SetClipboard { text: String },
    TypeClipboard,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct MacroScript {
    name: String,
    hotkey: String, // Hỗ trợ cả phím đơn ("F8") lẫn tổ hợp ("Ctrl+Shift+1")
    actions: Vec<MacroAction>,
}

// [MỚI] Lưu trạng thái nhấn/nhả của các phím bổ trợ
#[derive(Default)]
struct ModifierState {
    ctrl: AtomicBool,
    shift: AtomicBool,
    alt: AtomicBool,
}

impl ModifierState {
    fn update(&self, key: RKey, pressed: bool) -> bool {
        match key {
            RKey::ControlLeft | RKey::ControlRight => {
                self.ctrl.store(pressed, Ordering::Relaxed);
                true
            }
            RKey::ShiftLeft | RKey::ShiftRight => {
                self.shift.store(pressed, Ordering::Relaxed);
                true
            }
            RKey::Alt | RKey::AltGr => {
                self.alt.store(pressed, Ordering::Relaxed);
                true
            }
            _ => false,
        }
    }

    // Ghép tổ hợp phím hiện tại thành chuỗi chuẩn hóa, vd: "Ctrl+Shift+1" hoặc "F8"
    fn build_combo(&self, main_key: &str) -> String {
        let mut parts = Vec::with_capacity(4);
        if self.ctrl.load(Ordering::Relaxed) {
            parts.push("Ctrl");
        }
        if self.shift.load(Ordering::Relaxed) {
            parts.push("Shift");
        }
        if self.alt.load(Ordering::Relaxed) {
            parts.push("Alt");
        }
        parts.push(main_key);
        parts.join("+")
    }
}

fn key_to_name(key: RKey) -> Option<&'static str> {
    match key {
        RKey::F8 => Some("F8"),
        RKey::F9 => Some("F9"),
        RKey::F10 => Some("F10"),
        RKey::Num1 => Some("1"),
        RKey::Num2 => Some("2"),
        RKey::Num3 => Some("3"),
        RKey::KeyA => Some("A"),
        RKey::KeyS => Some("S"),
        RKey::KeyV => Some("V"),
        _ => None,
    }
}

// =========================================================================
// KHỐI 3 [CẬP NHẬT]: NẠP FILE & HOT-RELOAD `macros.json`
// =========================================================================
fn load_macros_from_disk() -> Result<Vec<MacroScript>, String> {
    let content = fs::read_to_string(MACRO_FILE).map_err(|e| e.to_string())?;
    serde_json::from_str(&content).map_err(|e| e.to_string())
}

fn load_or_create_macros() -> Vec<MacroScript> {
    if !Path::new(MACRO_FILE).exists() {
        let defaults = vec![
            MacroScript {
                name: "Go Clipboard + Chu ky".to_string(),
                hotkey: "Ctrl+Shift+1".to_string(), // [MỚI] Dùng tổ hợp phím
                actions: vec![
                    MacroAction::Delay { ms: 120 },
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
                name: "Ghi mau bao cao vao Clipboard".to_string(),
                hotkey: "Ctrl+Shift+2".to_string(), // [MỚI]
                actions: vec![MacroAction::SetClipboard {
                    text: "[Status] Build OK | All tests passed.".to_string(),
                }],
            },
        ];

        let json = serde_json::to_string_pretty(&defaults).expect("Loi serialize JSON");
        fs::write(MACRO_FILE, json).expect("Khong ghi duoc macros.json");
        println!("[Config] Da tao file mau '{}'.", MACRO_FILE);
        return defaults;
    }

    load_macros_from_disk().expect("File macros.json sai cu phap JSON")
}

// [MỚI] Luồng nền theo dõi thời gian sửa file `macros.json` để nạp nóng không cần khởi động lại
fn spawn_hot_reload_watcher(scripts: Arc<RwLock<Vec<MacroScript>>>) {
    thread::spawn(move || {
        let mut last_mod: Option<SystemTime> =
            fs::metadata(MACRO_FILE).and_then(|m| m.modified()).ok();

        loop {
            thread::sleep(Duration::from_millis(500));
            let current_mod = fs::metadata(MACRO_FILE).and_then(|m| m.modified()).ok();

            if current_mod != last_mod {
                last_mod = current_mod;
                match load_macros_from_disk() {
                    Ok(new_scripts) => {
                        if let Ok(mut guard) = scripts.write() {
                            *guard = new_scripts;
                            println!(
                                "\n[Hot-Reload] Da cap nhat {} kich ban tu '{}':",
                                guard.len(),
                                MACRO_FILE
                            );
                            for s in guard.iter() {
                                println!("  - [{}] : {}", s.hotkey, s.name);
                            }
                        }
                    }
                    Err(e) => {
                        eprintln!("[Hot-Reload] Loi JSON (giu nguyen ban cu): {}", e);
                    }
                }
            }
        }
    });
}

// =========================================================================
// KHỐI 4: BỘ THỰC THI KỊCH BẢN & MAIN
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
            MacroAction::Delay { ms } => thread::sleep(Duration::from_millis(*ms)),
            MacroAction::MoveMouse { x, y, relative } => {
                let coord = if *relative {
                    Coordinate::Rel
                } else {
                    Coordinate::Abs
                };
                let _ = enigo.move_mouse(*x, *y, coord);
            }
            MacroAction::Click { button } => {
                let btn = if button.eq_ignore_ascii_case("right") {
                    Button::Right
                } else {
                    Button::Left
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

fn main() {
    let initial_scripts = load_or_create_macros();
    println!(
        "[sys-macro] Da nap {} kich ban | RAM khoi dong: {:.2} MB",
        initial_scripts.len(),
        get_memory_usage_mb()
    );
    for s in &initial_scripts {
        println!("  - Nhan [{}] : {}", s.hotkey, s.name);
    }
    println!("  - Sua '{}' de Hot-Reload tu dong", MACRO_FILE);
    println!("  - Nhan [Esc] : Thoat chuong trinh\n");

    let scripts = Arc::new(RwLock::new(initial_scripts));
    let modifiers = Arc::new(ModifierState::default());
    let busy = Arc::new(AtomicBool::new(false));

    // [MỚI] Bật luồng theo dõi Hot-Reload
    spawn_hot_reload_watcher(Arc::clone(&scripts));

    let scripts_cb = Arc::clone(&scripts);
    let mods_cb = Arc::clone(&modifiers);
    let busy_cb = Arc::clone(&busy);

    let callback = move |event: Event| match event.event_type {
        EventType::KeyRelease(key) => {
            mods_cb.update(key, false);
        }
        EventType::KeyPress(key) => {
            if mods_cb.update(key, true) {
                return; // Chỉ cập nhật trạng thái Ctrl/Shift/Alt
            }

            if key == RKey::Escape {
                println!(
                    "\n[sys-macro] Thoat | RAM cuoi: {:.2} MB",
                    get_memory_usage_mb()
                );
                std::process::exit(0);
            }

            if let Some(key_name) = key_to_name(key) {
                let combo = mods_cb.build_combo(key_name);

                let matched = scripts_cb.read().ok().and_then(|list| {
                    list.iter()
                        .find(|s| s.hotkey.eq_ignore_ascii_case(&combo))
                        .cloned()
                });

                if let Some(script) = matched {
                    if busy_cb
                        .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
                        .is_err()
                    {
                        println!("[Macro] Dang chay kich ban khac, bo qua [{}].", combo);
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
        _ => {}
    };

    if let Err(error) = listen(callback) {
        eprintln!("[rdev] Loi lang nghe su kien OS: {:?}", error);
    }
}

// Chạy thử Bước 3:
// PowerShell

// cargo run --release
// Test Hot-Reload: Giữ app đang chạy, mở macros.json sửa "hotkey": "F8" thành "Ctrl+Shift+1" (hoặc sửa câu text) rồi bấm Ctrl+S — terminal sẽ lập tức in [Hot-Reload] Da cap nhat ... kich ban.

// Test tổ hợp phím: Nhấn Ctrl+Shift+1 trên Notepad để chạy kịch bản mới.

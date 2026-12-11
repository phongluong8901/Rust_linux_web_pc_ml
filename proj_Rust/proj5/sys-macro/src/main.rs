// Sang Bước 4 (Bước cuối của sys-macro): Ghi âm thao tác chuột/phím thực tế (Macro Recorder) lưu thẳng vào macros.json & Tối ưu 1 file binary siêu nhỏ.

// Điểm mới ở Bước 4:
// Macro Recorder (bấm F10 để Bắt đầu / Dừng ghi):

// Theo dõi tọa độ chuột (MouseMove), click chuột trái/phải (ButtonPress), phím gõ (KeyPress), và tự động tính khoảng trễ thực tế (Delay) giữa các thao tác.

// Khi bấm F10 lần 2 để dừng, toàn bộ chuỗi vừa ghi sẽ được lưu thẳng vào macros.json với phím tắt mặc định là Ctrl+Shift+3 (và Hot-Reload tự nạp ngay lập tức).

// Tối ưu 1 file binary trong Cargo.toml: Bật opt-level = "z", lto = true, strip = true, codegen-units = 1 để nén file .exe xuống kích thước tối thiểu, chạy ngầm siêu nhẹ.

use arboard::Clipboard;
use enigo::{Button, Coordinate, Direction, Enigo, Key, Keyboard, Mouse, Settings};
use rdev::{listen, Button as RButton, Event, EventType, Key as RKey};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock}; // [MỚI] Mutex cho trạng thái bộ ghi âm Recorder
use std::thread;
use std::time::{Duration, Instant, SystemTime};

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
// KHỐI 2: CẤU TRÚC KỊCH BẢN, MODIFIERS & BỘ GHI ÂM MACRO RECORDER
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
    hotkey: String,
    actions: Vec<MacroAction>,
}

// [MỚI] Trạng thái bộ ghi âm thao tác chuột/phím
struct Recorder {
    active: bool,
    last_time: Instant,
    last_mouse: (i32, i32),
    actions: Vec<MacroAction>,
}

impl Recorder {
    fn new() -> Self {
        Self {
            active: false,
            last_time: Instant::now(),
            last_mouse: (0, 0),
            actions: Vec::new(),
        }
    }

    fn start(&mut self) {
        self.active = true;
        self.last_time = Instant::now();
        self.actions.clear();
        println!("\n[Recorder] === BAT DAU GHI (bam F10 lan nua de dung & luu) ===");
    }

    fn push_delay_if_needed(&mut self) {
        let elapsed = self.last_time.elapsed().as_millis() as u64;
        if elapsed >= 20 {
            self.actions.push(MacroAction::Delay {
                ms: elapsed.min(5000),
            });
        }
        self.last_time = Instant::now();
    }

    fn record_click(&mut self, btn: &str) {
        if !self.active {
            return;
        }
        self.push_delay_if_needed();
        let (x, y) = self.last_mouse;
        self.actions.push(MacroAction::MoveMouse {
            x,
            y,
            relative: false,
        });
        self.actions.push(MacroAction::Click {
            button: btn.to_string(),
        });
    }

    fn record_key(&mut self, key: RKey) {
        if !self.active {
            return;
        }
        let action = match key {
            RKey::Return => Some(MacroAction::KeyClick {
                key: "enter".to_string(),
            }),
            RKey::Tab => Some(MacroAction::KeyClick {
                key: "tab".to_string(),
            }),
            RKey::Backspace => Some(MacroAction::KeyClick {
                key: "backspace".to_string(),
            }),
            RKey::Space => Some(MacroAction::TypeText {
                text: " ".to_string(),
            }),
            _ => rkey_to_char(key).map(|c| MacroAction::TypeText {
                text: c.to_string(),
            }),
        };

        if let Some(act) = action {
            self.push_delay_if_needed();
            self.actions.push(act);
        }
    }

    fn stop_and_take(&mut self) -> Vec<MacroAction> {
        self.active = false;
        let recorded = std::mem::take(&mut self.actions);
        println!(
            "[Recorder] === DUNG GHI: da thu {} buoc ===",
            recorded.len()
        );
        recorded
    }
}

fn rkey_to_char(key: RKey) -> Option<char> {
    match key {
        RKey::KeyA => Some('a'),
        RKey::KeyB => Some('b'),
        RKey::KeyC => Some('c'),
        RKey::KeyD => Some('d'),
        RKey::KeyE => Some('e'),
        RKey::KeyF => Some('f'),
        RKey::KeyG => Some('g'),
        RKey::KeyH => Some('h'),
        RKey::KeyI => Some('i'),
        RKey::KeyJ => Some('j'),
        RKey::KeyK => Some('k'),
        RKey::KeyL => Some('l'),
        RKey::KeyM => Some('m'),
        RKey::KeyN => Some('n'),
        RKey::KeyO => Some('o'),
        RKey::KeyP => Some('p'),
        RKey::KeyQ => Some('q'),
        RKey::KeyR => Some('r'),
        RKey::KeyS => Some('s'),
        RKey::KeyT => Some('t'),
        RKey::KeyU => Some('u'),
        RKey::KeyV => Some('v'),
        RKey::KeyW => Some('w'),
        RKey::KeyX => Some('x'),
        RKey::KeyY => Some('y'),
        RKey::KeyZ => Some('z'),
        RKey::Num0 => Some('0'),
        RKey::Num1 => Some('1'),
        RKey::Num2 => Some('2'),
        RKey::Num3 => Some('3'),
        RKey::Num4 => Some('4'),
        RKey::Num5 => Some('5'),
        RKey::Num6 => Some('6'),
        RKey::Num7 => Some('7'),
        RKey::Num8 => Some('8'),
        RKey::Num9 => Some('9'),
        _ => None,
    }
}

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
        RKey::Num1 => Some("1"),
        RKey::Num2 => Some("2"),
        RKey::Num3 => Some("3"),
        _ => None,
    }
}

// =========================================================================
// KHỐI 3: NẠP, LƯU & HOT-RELOAD `macros.json`
// =========================================================================
fn load_macros_from_disk() -> Result<Vec<MacroScript>, String> {
    let content = fs::read_to_string(MACRO_FILE).map_err(|e| e.to_string())?;
    serde_json::from_str(&content).map_err(|e| e.to_string())
}

// [MỚI] Lưu kịch bản vừa ghi âm vào `macros.json` dưới phím tắt `Ctrl+Shift+3`
fn save_recorded_macro(actions: Vec<MacroAction>) {
    if actions.is_empty() {
        println!("[Recorder] Khong co thao tac nao de luu.");
        return;
    }

    let mut list = load_macros_from_disk().unwrap_or_default();
    list.retain(|s| !s.hotkey.eq_ignore_ascii_case("Ctrl+Shift+3"));
    list.push(MacroScript {
        name: "Recorded Macro (F10)".to_string(),
        hotkey: "Ctrl+Shift+3".to_string(),
        actions,
    });

    match serde_json::to_string_pretty(&list) {
        Ok(json) => {
            if let Err(e) = fs::write(MACRO_FILE, json) {
                eprintln!("[Recorder] Loi ghi {}: {}", MACRO_FILE, e);
            } else {
                println!(
                    "[Recorder] Da luu vao '{}' -> bam [Ctrl+Shift+3] de phat lai!",
                    MACRO_FILE
                );
            }
        }
        Err(e) => eprintln!("[Recorder] Loi serialize: {}", e),
    }
}

fn load_or_create_macros() -> Vec<MacroScript> {
    if !Path::new(MACRO_FILE).exists() {
        let defaults = vec![
            MacroScript {
                name: "Go Clipboard + Chu ky".to_string(),
                hotkey: "Ctrl+Shift+1".to_string(),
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
                hotkey: "Ctrl+Shift+2".to_string(),
                actions: vec![MacroAction::SetClipboard {
                    text: "[Status] Build OK | All tests passed.".to_string(),
                }],
            },
        ];

        let json = serde_json::to_string_pretty(&defaults).expect("Loi serialize JSON");
        fs::write(MACRO_FILE, json).expect("Khong ghi duoc macros.json");
        return defaults;
    }

    load_macros_from_disk().expect("File macros.json sai cu phap JSON")
}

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
                    Err(e) => eprintln!("[Hot-Reload] Loi JSON (giu ban cu): {}", e),
                }
            }
        }
    });
}

// =========================================================================
// KHỐI 4: EXECUTION ENGINE & MAIN
// =========================================================================
fn execute_script(script: &MacroScript) {
    println!(
        "[Macro] Phat lai: '{}' ({} buoc)",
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
    println!("  - Nhan [F10] : Bat dau / Dung ghi am Macro (luu vao Ctrl+Shift+3)");
    println!("  - Nhan [Esc] : Thoat chuong trinh\n");

    let scripts = Arc::new(RwLock::new(initial_scripts));
    let modifiers = Arc::new(ModifierState::default());
    let recorder = Arc::new(Mutex::new(Recorder::new()));
    let busy = Arc::new(AtomicBool::new(false));

    spawn_hot_reload_watcher(Arc::clone(&scripts));

    let scripts_cb = Arc::clone(&scripts);
    let mods_cb = Arc::clone(&modifiers);
    let rec_cb = Arc::clone(&recorder);
    let busy_cb = Arc::clone(&busy);

    let callback = move |event: Event| match event.event_type {
        // [MỚI] Luôn cập nhật tọa độ chuột mới nhất để Recorder biết vị trí click
        EventType::MouseMove { x, y } => {
            if let Ok(mut rec) = rec_cb.lock() {
                rec.last_mouse = (x as i32, y as i32);
            }
        }
        // [MỚI] Ghi nhận click chuột trái/phải khi đang bật Recorder
        EventType::ButtonPress(btn) => {
            if let Ok(mut rec) = rec_cb.lock() {
                match btn {
                    RButton::Left => rec.record_click("left"),
                    RButton::Right => rec.record_click("right"),
                    _ => {}
                }
            }
        }
        EventType::KeyRelease(key) => {
            mods_cb.update(key, false);
        }
        EventType::KeyPress(key) => {
            if mods_cb.update(key, true) {
                return;
            }

            if key == RKey::Escape {
                println!(
                    "\n[sys-macro] Thoat | RAM cuoi: {:.2} MB",
                    get_memory_usage_mb()
                );
                std::process::exit(0);
            }

            // [MỚI] Phím F10: Bật / Tắt chế độ ghi âm Macro
            if key == RKey::F10 {
                if let Ok(mut rec) = rec_cb.lock() {
                    if !rec.active {
                        rec.start();
                    } else {
                        let actions = rec.stop_and_take();
                        thread::spawn(move || save_recorded_macro(actions));
                    }
                }
                return;
            }

            // Nếu đang ghi âm thì thu lại phím bấm thay vì kích hoạt macro khác
            if let Ok(mut rec) = rec_cb.lock() {
                if rec.active {
                    rec.record_key(key);
                    return;
                }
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

// Build bản Release tối ưu & kiểm tra kích thước 1 file .exe
// PowerShell

// cargo build --release
// Get-Item .\target\release\sys-macro.exe | Select-Object Name, @{Name="SizeMB";Expression={[math]::Round($_.Length / 1MB, 2)}}
// .\target\release\sys-macro.exe
// Bấm F10, click vào Notepad, gõ vài chữ, rồi bấm F10 lần nữa để dừng ghi.

// Bấm Ctrl+Shift+3 để xem nó phát lại y hệt thao tác bạn vừa ghi.

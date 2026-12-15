use std::env;
use std::ffi::c_void;
use std::ptr; // [M] Tạo con trỏ null_mut() cho HWND rỗng thay vì truyền None
use windows::Win32::Foundation::{BOOL, HWND, LPARAM, RECT};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, VK_LEFT, VK_RIGHT, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetForegroundWindow, GetMessageW, GetWindowLongW, GetWindowRect,
    GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible, SetWindowPos,
    ShowWindow, SystemParametersInfoW, GWL_EXSTYLE, HWND_NOTOPMOST, HWND_TOPMOST, MSG,
    SPI_GETWORKAREA, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SW_HIDE, SW_RESTORE,
    SW_SHOW, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, WM_HOTKEY, WS_EX_TOPMOST,
};

const HK_LEFT: i32 = 1;
const HK_RIGHT: i32 = 2;
const HK_MAX: i32 = 3;
const HK_TOPMOST: i32 = 4;
const HK_QUIT: i32 = 5;

struct WindowInfo {
    hwnd: isize,
    pid: u32,
    title: String,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
}

struct EnumContext {
    include_hidden: bool,
    windows: Vec<WindowInfo>,
}

unsafe extern "system" fn enum_window_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    unsafe {
        // [M] Bọc khối unsafe theo chuẩn edition 2024 để hết cảnh báo E0133
        let ctx = &mut *(lparam.0 as *mut EnumContext);

        if !ctx.include_hidden && !IsWindowVisible(hwnd).as_bool() {
            return BOOL(1);
        }

        let len = GetWindowTextLengthW(hwnd);
        if len <= 0 {
            return BOOL(1);
        }

        let mut buf = vec![0_u16; (len + 1) as usize];
        let copied = GetWindowTextW(hwnd, &mut buf);
        if copied <= 0 {
            return BOOL(1);
        }
        let title = String::from_utf16_lossy(&buf[..copied as usize]);

        let mut rect = RECT::default();
        let _ = GetWindowRect(hwnd, &mut rect);
        let w = rect.right - rect.left;
        let h = rect.bottom - rect.top;

        if w <= 0 || h <= 0 {
            return BOOL(1);
        }

        let mut pid = 0_u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));

        ctx.windows.push(WindowInfo {
            hwnd: hwnd.0 as isize,
            pid,
            title,
            x: rect.left,
            y: rect.top,
            w,
            h,
        });

        BOOL(1)
    }
}

fn list_windows(include_hidden: bool) -> Result<Vec<WindowInfo>, windows::core::Error> {
    let mut ctx = EnumContext {
        include_hidden,
        windows: Vec::new(),
    };
    unsafe {
        EnumWindows(
            Some(enum_window_proc),
            LPARAM(&mut ctx as *mut EnumContext as isize),
        )?;
    }
    Ok(ctx.windows)
}

fn resolve_window(target: &str, include_hidden: bool) -> Result<WindowInfo, String> {
    let list = list_windows(include_hidden).map_err(|e| e.to_string())?;
    let hex_str = target
        .trim()
        .trim_start_matches("0x")
        .trim_start_matches("0X");

    if let Ok(raw_hwnd) = isize::from_str_radix(hex_str, 16) {
        if let Some(found) = list.into_iter().find(|w| w.hwnd == raw_hwnd) {
            return Ok(found);
        }
    }

    let list = list_windows(include_hidden).map_err(|e| e.to_string())?;
    let kw = target.to_ascii_lowercase();
    list.into_iter()
        .find(|w| w.title.to_ascii_lowercase().contains(&kw))
        .ok_or_else(|| format!("Khong tim thay cua so khop voi '{target}'"))
}

fn get_work_area() -> Result<RECT, windows::core::Error> {
    let mut area = RECT::default();
    unsafe {
        SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some(&mut area as *mut RECT as *mut c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )?;
    }
    Ok(area)
}

fn tile_window(win: &WindowInfo, layout: &str) -> Result<(), String> {
    let work = get_work_area().map_err(|e| e.to_string())?;
    let total_w = work.right - work.left;
    let total_h = work.bottom - work.top;
    let half_w = total_w / 2;
    let half_h = total_h / 2;

    let (x, y, w, h) = match layout {
        "left" => (work.left, work.top, half_w, total_h),
        "right" => (work.left + half_w, work.top, half_w, total_h),
        "tl" => (work.left, work.top, half_w, half_h),
        "tr" => (work.left + half_w, work.top, half_w, half_h),
        "bl" => (work.left, work.top + half_h, half_w, half_h),
        "br" => (work.left + half_w, work.top + half_h, half_w, half_h),
        "max" => (work.left, work.top, total_w, total_h),
        _ => {
            return Err(format!(
                "Bo cuc khong hop le: '{layout}' (dung: left|right|tl|tr|bl|br|max)"
            ))
        }
    };

    let hwnd = HWND(win.hwnd as *mut c_void);
    unsafe {
        let _ = ShowWindow(hwnd, SW_RESTORE);
        SetWindowPos(
            hwnd,
            HWND(ptr::null_mut()), // [M] Truyền HWND rỗng trực tiếp thay cho None
            x,
            y,
            w,
            h,
            SWP_NOZORDER | SWP_NOACTIVATE,
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn set_topmost(win: &WindowInfo, enable: bool) -> Result<(), String> {
    let hwnd = HWND(win.hwnd as *mut c_void);
    let layer = if enable { HWND_TOPMOST } else { HWND_NOTOPMOST };
    unsafe {
        SetWindowPos(
            hwnd,
            layer, // [M] Truyền trực tiếp HWND (HWND_TOPMOST / HWND_NOTOPMOST), bỏ Some(...)
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn set_visible(win: &WindowInfo, visible: bool) {
    let hwnd = HWND(win.hwnd as *mut c_void);
    let cmd = if visible { SW_SHOW } else { SW_HIDE };
    unsafe {
        let _ = ShowWindow(hwnd, cmd);
    }
}

fn get_foreground_info() -> Option<WindowInfo> {
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.0.is_null() {
            return None;
        }
        let len = GetWindowTextLengthW(hwnd);
        let mut title = String::from("(Khong tieu de)");
        if len > 0 {
            let mut buf = vec![0_u16; (len + 1) as usize];
            let copied = GetWindowTextW(hwnd, &mut buf);
            if copied > 0 {
                title = String::from_utf16_lossy(&buf[..copied as usize]);
            }
        }
        Some(WindowInfo {
            hwnd: hwnd.0 as isize,
            pid: 0,
            title,
            x: 0,
            y: 0,
            w: 0,
            h: 0,
        })
    }
}

fn is_window_topmost(win: &WindowInfo) -> bool {
    let hwnd = HWND(win.hwnd as *mut c_void);
    unsafe {
        let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        (ex_style & WS_EX_TOPMOST.0) != 0
    }
}

fn run_hotkey_daemon() -> Result<(), Box<dyn std::error::Error>> {
    let mods = MOD_CONTROL | MOD_ALT | MOD_NOREPEAT;
    let null_hwnd = HWND(ptr::null_mut()); // [M] HWND rỗng dùng chung cho RegisterHotKey / GetMessageW / UnregisterHotKey

    unsafe {
        RegisterHotKey(null_hwnd, HK_LEFT, mods, VK_LEFT.0 as u32)?; // [M]
        RegisterHotKey(null_hwnd, HK_RIGHT, mods, VK_RIGHT.0 as u32)?; // [M]
        RegisterHotKey(null_hwnd, HK_MAX, mods, VK_UP.0 as u32)?; // [M]
        RegisterHotKey(null_hwnd, HK_TOPMOST, mods, b'T' as u32)?; // [M]
        RegisterHotKey(null_hwnd, HK_QUIT, mods, b'Q' as u32)?; // [M]
    }

    println!("[HOTKEY] Dang chay ngam. Bam phim tat bat ky dau tren Windows:");
    println!("  - Ctrl + Alt + Left  : Chia cua so dang focus sang nua TRAI");
    println!("  - Ctrl + Alt + Right : Chia cua so dang focus sang nua PHAI");
    println!("  - Ctrl + Alt + Up    : Phong to vua vung lam viec (MAX)");
    println!("  - Ctrl + Alt + T     : Bat/Tat ghim Always on Top");
    println!("  - Ctrl + Alt + Q     : Thoat chuong trinh\n");

    let mut msg = MSG::default();
    unsafe {
        while GetMessageW(&mut msg, null_hwnd, 0, 0).as_bool() {
            // [M]
            if msg.message == WM_HOTKEY {
                let id = msg.wParam.0 as i32;
                if id == HK_QUIT {
                    println!("[HOTKEY] Da nhan Ctrl+Alt+Q -> Thoat.");
                    break;
                }

                if let Some(win) = get_foreground_info() {
                    match id {
                        HK_LEFT => {
                            let _ = tile_window(&win, "left");
                            println!("[HOTKEY] Left -> {}", win.title);
                        }
                        HK_RIGHT => {
                            let _ = tile_window(&win, "right");
                            println!("[HOTKEY] Right -> {}", win.title);
                        }
                        HK_MAX => {
                            let _ = tile_window(&win, "max");
                            println!("[HOTKEY] Max -> {}", win.title);
                        }
                        HK_TOPMOST => {
                            let next_state = !is_window_topmost(&win);
                            let _ = set_topmost(&win, next_state);
                            println!(
                                "[HOTKEY] Topmost={} -> {}",
                                if next_state { "ON" } else { "OFF" },
                                win.title
                            );
                        }
                        _ => {}
                    }
                }
            }
        }

        for id in [HK_LEFT, HK_RIGHT, HK_MAX, HK_TOPMOST, HK_QUIT] {
            let _ = UnregisterHotKey(null_hwnd, id); // [M]
        }
    }

    Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = env::args().collect();

    match args.get(1).map(String::as_str) {
        None | Some("list") => {
            let filter = args.get(2).map(|s| s.to_ascii_lowercase());
            let mut list = list_windows(false)?;
            if let Some(ref kw) = filter {
                list.retain(|w| w.title.to_ascii_lowercase().contains(kw));
            }

            println!("Tim thay {} cua so dang mo:\n", list.len());
            println!(
                "{:<10} | {:<7} | {:<18} | {}",
                "HWND", "PID", "Vi tri & Kich thuoc", "Tieu de cua so"
            );
            println!("{}", "-".repeat(86));

            for w in list {
                let geom = format!("({},{}) {}x{}", w.x, w.y, w.w, w.h);
                let short_title: String = w.title.chars().take(42).collect();
                println!(
                    "0x{:08X} | {:<7} | {:<18} | {}",
                    w.hwnd, w.pid, geom, short_title
                );
            }
        }
        Some("tile") => {
            let (Some(target), Some(layout)) = (args.get(2), args.get(3)) else {
                eprintln!(
                    "Cach dung: cargo run -- tile <HWND|tu_khoa> <left|right|tl|tr|bl|br|max>"
                );
                return Ok(());
            };
            let win = resolve_window(target, false)?;
            tile_window(&win, layout)?;
            println!("[OK] Da chia '{layout}' cho: {}", win.title);
        }
        Some("top") | Some("untop") => {
            let enable = args[1] == "top";
            let Some(target) = args.get(2) else {
                eprintln!("Cach dung: cargo run -- {} <HWND|tu_khoa>", args[1]);
                return Ok(());
            };
            let win = resolve_window(target, false)?;
            set_topmost(&win, enable)?;
            println!(
                "[OK] {} Always on Top: {}",
                if enable { "Da ghim" } else { "Da go ghim" },
                win.title
            );
        }
        Some("hide") | Some("show") => {
            let visible = args[1] == "show";
            let Some(target) = args.get(2) else {
                eprintln!("Cach dung: cargo run -- {} <HWND|tu_khoa>", args[1]);
                return Ok(());
            };
            let win = resolve_window(target, visible)?;
            set_visible(&win, visible);
            println!(
                "[OK] {} cua so: {}",
                if visible { "Da hien lai" } else { "Da an" },
                win.title
            );
        }
        Some("hotkeys") => run_hotkey_daemon()?,
        Some(other) => {
            eprintln!("Lenh khong hop le: '{other}'.");
            eprintln!("Ho tro: list | tile | top | untop | hide | show | hotkeys");
        }
    }

    Ok(())
}

// 2. Chạy và kiểm tra
// cargo run -- tile notepad left
// cargo run -- tile notepad tr
// cargo run -- top notepad
// cargo run -- untop notepad
// cargo run -- hide notepad
// cargo run -- show notepad
// cargo run -- hotkeys

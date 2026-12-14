// Sang Bước 3 (bước cuối của tray-launcher): đọc danh sách lệnh và phím tắt từ file cấu hình ngoài launcher.json, tự sinh menu động theo config, kèm nút Mo launcher.json và Reload Config để cập nhật lệnh/phím tắt ngay lúc đang chạy mà không cần biên dịch lại.

use global_hotkey::{
    hotkey::{Code, HotKey, Modifiers},
    GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState,
};
use serde::{Deserialize, Serialize}; // [M] Serialize/Deserialize cho launcher.json
use std::collections::HashMap; // [M] Ánh xạ MenuId / HotKeyId -> cấu hình lệnh
use std::fs; // [M] Đọc/ghi launcher.json
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};
use tao::event_loop::{ControlFlow, EventLoop};
use tray_icon::{
    menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem},
    Icon, TrayIcon, TrayIconBuilder,
};

const CONFIG_FILE: &str = "launcher.json"; // [M] File cấu hình lệnh & phím tắt

// [M] Một mục lệnh trong launcher.json
#[derive(Debug, Clone, Serialize, Deserialize)]
struct ActionConfig {
    label: String,
    command: String,
    #[serde(default)]
    args: Vec<String>,
    hotkey: Option<String>, // Vd: "Ctrl+Alt+N"
}

// [M] Toàn bộ cấu trúc file launcher.json
#[derive(Debug, Serialize, Deserialize)]
struct LauncherConfig {
    actions: Vec<ActionConfig>,
}

// [M] Cấu hình mẫu tự sinh ra nếu chưa có launcher.json
impl Default for LauncherConfig {
    fn default() -> Self {
        Self {
            actions: vec![
                ActionConfig {
                    label: "Mo Notepad".into(),
                    command: "notepad.exe".into(),
                    args: vec![],
                    hotkey: Some("Ctrl+Alt+N".into()),
                },
                ActionConfig {
                    label: "Mo Calculator".into(),
                    command: "calc.exe".into(),
                    args: vec![],
                    hotkey: Some("Ctrl+Alt+C".into()),
                },
                ActionConfig {
                    label: "Mo Explorer (O D:)".into(),
                    command: "explorer.exe".into(),
                    args: vec!["D:\\".into()],
                    hotkey: Some("Ctrl+Alt+E".into()),
                },
            ],
        }
    }
}

// [M] Trạng thái động được dựng lại mỗi lần nạp hoặc Reload Config
struct DynamicState {
    menu_actions: HashMap<MenuId, ActionConfig>,
    hotkey_actions: HashMap<u32, ActionConfig>,
    registered_hotkeys: Vec<HotKey>,
    edit_id: MenuId,
    reload_id: MenuId,
    quit_id: MenuId,
}

fn create_default_icon() -> Icon {
    let width = 32_u32;
    let height = 32_u32;
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);

    for y in 0..height {
        for x in 0..width {
            let is_border = x < 3 || x >= width - 3 || y < 3 || y >= height - 3;
            let (r, g, b, a) = if is_border {
                (15, 90, 160, 255)
            } else {
                (0, 200, 255, 255)
            };
            rgba.extend_from_slice(&[r, g, b, a]);
        }
    }

    Icon::from_rgba(rgba, width, height).expect("Khong tao duoc icon RGBA")
}

// [M] Chạy lệnh kèm danh sách tham số args từ launcher.json
fn launch_action(action: &ActionConfig) {
    match Command::new(&action.command).args(&action.args).spawn() {
        Ok(_) => println!(
            "[RUN] {} ({} {:?})",
            action.label, action.command, action.args
        ),
        Err(e) => eprintln!("[LOI] Khong chay duoc '{}': {e}", action.command),
    }
}

// [M] Đọc launcher.json; nếu chưa có thì tự tạo file mẫu
fn load_or_init_config() -> Result<LauncherConfig, Box<dyn std::error::Error>> {
    let path = Path::new(CONFIG_FILE);
    if path.exists() {
        let content = fs::read_to_string(path)?;
        let cfg: LauncherConfig = serde_json::from_str(&content)?;
        return Ok(cfg);
    }

    let cfg = LauncherConfig::default();
    let json = serde_json::to_string_pretty(&cfg)?;
    fs::write(path, json)?;
    println!("[CONFIG] Da tao file mau '{CONFIG_FILE}'.");
    Ok(cfg)
}

// [M] Phân tích chuỗi phím tắt (vd: "Ctrl+Alt+N", "Ctrl+Shift+F1") thành HotKey
fn parse_hotkey(spec: &str) -> Option<HotKey> {
    let mut mods = Modifiers::empty();
    let mut key_code: Option<Code> = None;

    for raw in spec.split('+') {
        let token = raw.trim().to_uppercase();
        match token.as_str() {
            "CTRL" | "CONTROL" => mods |= Modifiers::CONTROL,
            "ALT" => mods |= Modifiers::ALT,
            "SHIFT" => mods |= Modifiers::SHIFT,
            "WIN" | "SUPER" | "META" => mods |= Modifiers::SUPER,
            other => {
                key_code = match other {
                    "A" => Some(Code::KeyA),
                    "B" => Some(Code::KeyB),
                    "C" => Some(Code::KeyC),
                    "D" => Some(Code::KeyD),
                    "E" => Some(Code::KeyE),
                    "F" => Some(Code::KeyF),
                    "G" => Some(Code::KeyG),
                    "H" => Some(Code::KeyH),
                    "I" => Some(Code::KeyI),
                    "J" => Some(Code::KeyJ),
                    "K" => Some(Code::KeyK),
                    "L" => Some(Code::KeyL),
                    "M" => Some(Code::KeyM),
                    "N" => Some(Code::KeyN),
                    "O" => Some(Code::KeyO),
                    "P" => Some(Code::KeyP),
                    "Q" => Some(Code::KeyQ),
                    "R" => Some(Code::KeyR),
                    "S" => Some(Code::KeyS),
                    "T" => Some(Code::KeyT),
                    "U" => Some(Code::KeyU),
                    "V" => Some(Code::KeyV),
                    "W" => Some(Code::KeyW),
                    "X" => Some(Code::KeyX),
                    "Y" => Some(Code::KeyY),
                    "Z" => Some(Code::KeyZ),
                    "0" => Some(Code::Digit0),
                    "1" => Some(Code::Digit1),
                    "2" => Some(Code::Digit2),
                    "3" => Some(Code::Digit3),
                    "4" => Some(Code::Digit4),
                    "5" => Some(Code::Digit5),
                    "6" => Some(Code::Digit6),
                    "7" => Some(Code::Digit7),
                    "8" => Some(Code::Digit8),
                    "9" => Some(Code::Digit9),
                    "F1" => Some(Code::F1),
                    "F2" => Some(Code::F2),
                    "F3" => Some(Code::F3),
                    "F4" => Some(Code::F4),
                    "F5" => Some(Code::F5),
                    "F6" => Some(Code::F6),
                    "F7" => Some(Code::F7),
                    "F8" => Some(Code::F8),
                    "F9" => Some(Code::F9),
                    "F10" => Some(Code::F10),
                    "F11" => Some(Code::F11),
                    "F12" => Some(Code::F12),
                    _ => None,
                };
            }
        }
    }

    let code = key_code?;
    let opt_mods = if mods.is_empty() { None } else { Some(mods) };
    Some(HotKey::new(opt_mods, code))
}

// [M] Dựng lại toàn bộ Menu khay hệ thống và đăng ký lại HotKey từ launcher.json
fn build_dynamic_state(
    cfg: &LauncherConfig,
    hotkey_manager: &GlobalHotKeyManager,
    old_hotkeys: &[HotKey],
) -> (Menu, DynamicState) {
    if !old_hotkeys.is_empty() {
        let _ = hotkey_manager.unregister_all(old_hotkeys);
    }

    let menu = Menu::new();
    let mut menu_actions = HashMap::new();
    let mut hotkey_actions = HashMap::new();
    let mut registered_hotkeys = Vec::new();

    for action in &cfg.actions {
        let text = match &action.hotkey {
            Some(hk) if !hk.trim().is_empty() => format!("{} ({})", action.label, hk.trim()),
            _ => action.label.clone(),
        };
        let item = MenuItem::new(text, true, None);
        menu_actions.insert(item.id().clone(), action.clone());
        let _ = menu.append(&item);

        if let Some(hk_str) = &action.hotkey {
            match parse_hotkey(hk_str) {
                Some(hk) => match hotkey_manager.register(hk) {
                    Ok(()) => {
                        hotkey_actions.insert(hk.id(), action.clone());
                        registered_hotkeys.push(hk);
                        println!("[HOTKEY] {} -> {}", hk_str, action.label);
                    }
                    Err(e) => eprintln!("[LOI] Khong dang ky duoc '{hk_str}': {e}"),
                },
                None => eprintln!("[LOI] Phim tat khong hop le trong config: '{hk_str}'"),
            }
        }
    }

    let item_edit = MenuItem::new("Mo launcher.json", true, None);
    let item_reload = MenuItem::new("Reload Config", true, None);
    let item_quit = MenuItem::new("Thoat (Ctrl+Alt+Q)", true, None);

    let edit_id = item_edit.id().clone();
    let reload_id = item_reload.id().clone();
    let quit_id = item_quit.id().clone();

    let _ = menu.append_items(&[
        &PredefinedMenuItem::separator(),
        &item_edit,
        &item_reload,
        &PredefinedMenuItem::separator(),
        &item_quit,
    ]);

    let state = DynamicState {
        menu_actions,
        hotkey_actions,
        registered_hotkeys,
        edit_id,
        reload_id,
        quit_id,
    };

    (menu, state)
}

// [M] Nạp lại file cấu hình và gắn menu mới vào TrayIcon đang chạy
fn reload_config(
    tray_icon: &TrayIcon,
    hotkey_manager: &GlobalHotKeyManager,
    state: &mut DynamicState,
) {
    match load_or_init_config() {
        Ok(cfg) => {
            println!(
                "[CONFIG] Dang tai lai '{}' ({} lenh)...",
                CONFIG_FILE,
                cfg.actions.len()
            );
            let (new_menu, new_state) =
                build_dynamic_state(&cfg, hotkey_manager, &state.registered_hotkeys);
            tray_icon.set_menu(Some(Box::new(new_menu)));
            *state = new_state;
            println!("[CONFIG] Reload thanh cong!");
        }
        Err(e) => eprintln!("[LOI] Khong doc duoc '{CONFIG_FILE}': {e}"),
    }
}

fn main() {
    let event_loop = EventLoop::new();

    let hotkey_manager =
        GlobalHotKeyManager::new().expect("Khong khoi tao duoc GlobalHotKeyManager");

    // Phím thoát cố định Ctrl+Alt+Q (không bị gỡ khi reload)
    let hk_quit = HotKey::new(Some(Modifiers::CONTROL | Modifiers::ALT), Code::KeyQ);
    hotkey_manager
        .register(hk_quit)
        .expect("Khong dang ky duoc Ctrl+Alt+Q");

    // [M] Nạp launcher.json và dựng menu + hotkey động lần đầu
    let cfg = load_or_init_config().expect("Khong nap duoc launcher.json");
    let (tray_menu, mut state) = build_dynamic_state(&cfg, &hotkey_manager, &[]);

    let tray_icon = TrayIconBuilder::new()
        .with_menu(Box::new(tray_menu))
        .with_tooltip("RustPC Tray Launcher")
        .with_icon(create_default_icon())
        .build()
        .expect("Khong khoi tao duoc TrayIcon");

    println!("[TRAY] Dang chay duoi khay he thong. Bam Ctrl+Alt+Q de thoat.");

    let menu_channel = MenuEvent::receiver();
    let hotkey_channel = GlobalHotKeyEvent::receiver();

    event_loop.run(move |_event, _, control_flow| {
        *control_flow = ControlFlow::WaitUntil(Instant::now() + Duration::from_millis(50));

        // Xử lý click menu chuột phải
        if let Ok(event) = menu_channel.try_recv() {
            if event.id == state.quit_id {
                println!("[TRAY] Dang thoat...");
                *control_flow = ControlFlow::Exit;
            } else if event.id == state.edit_id {
                let _ = Command::new("notepad.exe").arg(CONFIG_FILE).spawn();
            } else if event.id == state.reload_id {
                reload_config(&tray_icon, &hotkey_manager, &mut state);
            } else if let Some(action) = state.menu_actions.get(&event.id) {
                launch_action(action);
            }
        }

        // Xử lý phím tắt toàn cục
        if let Ok(event) = hotkey_channel.try_recv() {
            if event.state == HotKeyState::Pressed {
                if event.id == hk_quit.id() {
                    println!("[HOTKEY] Ctrl+Alt+Q -> Dang thoat...");
                    *control_flow = ControlFlow::Exit;
                } else if let Some(action) = state.hotkey_actions.get(&event.id) {
                    launch_action(action);
                }
            }
        }
    });
}

// 3. Chạy và kiểm tra
// PowerShell

// cargo run
// Lần đầu chạy sẽ tự sinh file launcher.json với 3 lệnh sẵn (Notepad, Calculator, Explorer D:\).

// Click chuột phải vào icon xanh Cyan → chọn Mo launcher.json → thêm thử 1 mục mới (vd: mở PowerShell với Ctrl+Alt+P), bấm Ctrl+S lưu lại.

// Click chuột phải vào icon → chọn Reload Config → menu và phím tắt mới lập tức có hiệu lực mà không cần tắt app.

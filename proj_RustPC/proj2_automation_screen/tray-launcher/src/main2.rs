// Sang Bước 2 của tray-launcher: gắn global-hotkey để đăng ký tổ hợp phím toàn cục trên Windows (Ctrl + Alt + N mở Notepad, Ctrl + Alt + C mở Calculator, Ctrl + Alt + Q thoát) — bấm ở bất kỳ cửa sổ nào cũng ăn ngay.

use global_hotkey::{
    hotkey::{Code, HotKey, Modifiers},
    GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState,
}; // [M] Quản lý và nhận sự kiện phím tắt toàn cục
use std::process::Command;
use std::time::{Duration, Instant};
use tao::event_loop::{ControlFlow, EventLoop};
use tray_icon::{
    menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem},
    Icon, TrayIconBuilder,
};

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

fn launch_app(program: &str) {
    match Command::new(program).spawn() {
        Ok(_) => println!("[TRAY] Da mo '{program}'"),
        Err(e) => eprintln!("[LOI] Khong mo duoc '{program}': {e}"),
    }
}

fn main() {
    let event_loop = EventLoop::new();

    // [M] Cập nhật nhãn menu có ghi chú phím tắt tương ứng
    let item_notepad = MenuItem::new("Mo Notepad (Ctrl+Alt+N)", true, None);
    let item_calc = MenuItem::new("Mo Calculator (Ctrl+Alt+C)", true, None);
    let item_quit = MenuItem::new("Thoat (Ctrl+Alt+Q)", true, None);

    let notepad_id = item_notepad.id().clone();
    let calc_id = item_calc.id().clone();
    let quit_id = item_quit.id().clone();

    let tray_menu = Menu::new();
    tray_menu
        .append_items(&[
            &item_notepad,
            &item_calc,
            &PredefinedMenuItem::separator(),
            &item_quit,
        ])
        .expect("Khong gan duoc menu");

    let _tray_icon = TrayIconBuilder::new()
        .with_menu(Box::new(tray_menu))
        .with_tooltip("RustPC Tray Launcher")
        .with_icon(create_default_icon())
        .build()
        .expect("Khong khoi tao duoc TrayIcon");

    // [M] Khởi tạo GlobalHotKeyManager và đăng ký 3 tổ hợp phím toàn cục
    let hotkey_manager =
        GlobalHotKeyManager::new().expect("Khong khoi tao duoc GlobalHotKeyManager");
    let mods = Some(Modifiers::CONTROL | Modifiers::ALT);

    let hk_notepad = HotKey::new(mods, Code::KeyN);
    let hk_calc = HotKey::new(mods, Code::KeyC);
    let hk_quit = HotKey::new(mods, Code::KeyQ);

    hotkey_manager
        .register(hk_notepad)
        .expect("Khong dang ky duoc Ctrl+Alt+N");
    hotkey_manager
        .register(hk_calc)
        .expect("Khong dang ky duoc Ctrl+Alt+C");
    hotkey_manager
        .register(hk_quit)
        .expect("Khong dang ky duoc Ctrl+Alt+Q");

    println!("[TRAY] Dang chay duoi khay he thong Windows.");
    println!("[HOTKEY] Ctrl+Alt+N: Notepad | Ctrl+Alt+C: Calculator | Ctrl+Alt+Q: Thoat");

    let menu_channel = MenuEvent::receiver();
    let hotkey_channel = GlobalHotKeyEvent::receiver(); // [M] Kênh nhận sự kiện phím tắt toàn cục

    event_loop.run(move |_event, _, control_flow| {
        // [M] Giữ _tray_icon và hotkey_manager sống suốt vòng đời ứng dụng
        let _keep_alive = (&_tray_icon, &hotkey_manager);

        *control_flow = ControlFlow::WaitUntil(Instant::now() + Duration::from_millis(50));

        // Xử lý click menu chuột phải
        if let Ok(event) = menu_channel.try_recv() {
            if event.id == notepad_id {
                launch_app("notepad.exe");
            } else if event.id == calc_id {
                launch_app("calc.exe");
            } else if event.id == quit_id {
                println!("[TRAY] Dang thoat...");
                *control_flow = ControlFlow::Exit;
            }
        }

        // [M] Xử lý phím tắt toàn cục (chỉ kích hoạt lúc nhấn xuống Pressed để tránh chạy 2 lần)
        if let Ok(event) = hotkey_channel.try_recv() {
            if event.state == HotKeyState::Pressed {
                if event.id == hk_notepad.id() {
                    println!("[HOTKEY] Ctrl+Alt+N");
                    launch_app("notepad.exe");
                } else if event.id == hk_calc.id() {
                    println!("[HOTKEY] Ctrl+Alt+C");
                    launch_app("calc.exe");
                } else if event.id == hk_quit.id() {
                    println!("[HOTKEY] Ctrl+Alt+Q -> Dang thoat...");
                    *control_flow = ControlFlow::Exit;
                }
            }
        }
    });
}

// 3. Chạy và kiểm tra
// PowerShell

// cargo run
// Thu nhỏ hoặc chuyển sang cửa sổ khác (trình duyệt, VS Code, màn hình Desktop).

// Bấm Ctrl + Alt + N → Notepad bật lên ngay.

// Bấm Ctrl + Alt + C → Calculator bật lên ngay.

// Bấm Ctrl + Alt + Q → chương trình thoát sạch và gỡ biểu tượng khỏi khay hệ thống.

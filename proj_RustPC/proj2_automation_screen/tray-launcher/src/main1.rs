// --- 1. IMPORT CÁC THƯ VIỆN CẦN THIẾT ---
use std::process::Command; // Chạy ứng dụng ngoài trên Windows (notepad, calc...)
use std::time::{Duration, Instant}; // Đặt nhịp kiểm tra sự kiện menu (50ms) cho nhẹ CPU
use tao::event_loop::{ControlFlow, EventLoop}; // Vòng lặp thông điệp hệ điều hành (bắt buộc cho khay hệ thống)
use tray_icon::{
    menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem}, // Tạo menu, từng dòng mục, đường kẻ ngang và nhận sự kiện click
    Icon,
    TrayIconBuilder, // Tạo ảnh icon và dựng biểu tượng dưới khay hệ thống
};

// --- 2. TỰ SINH ICON 32x32 BẰNG CODE (KHÔNG CẦN FILE .ICO/.PNG NGOÀI) ---

fn create_default_icon() -> Icon {
    let width = 32_u32;
    let height = 32_u32;
    // Mỗi pixel gồm 4 byte: R, G, B, A (tổng 32 * 32 * 4 = 4096 bytes)
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);

    for y in 0..height {
        for x in 0..width {
            // Vẽ viền ngoài màu xanh đậm, bên trong màu xanh Cyan nổi bật trên thanh Taskbar
            let is_border = x < 3 || x >= width - 3 || y < 3 || y >= height - 3;
            let (r, g, b, a) = if is_border {
                (15, 90, 160, 255) // Xanh dương đậm
            } else {
                (0, 200, 255, 255) // Xanh Cyan sáng
            };
            rgba.extend_from_slice(&[r, g, b, a]);
        }
    }

    // Chuyển mảng pixel RGBA thành kiểu Icon của tray-icon
    Icon::from_rgba(rgba, width, height).expect("Khong tao duoc icon RGBA")
}

// --- 3. HÀM CHẠY ỨNG DỤNG NGOÀI ---

fn launch_app(program: &str) {
    // `.spawn()` chạy tiến trình con độc lập, không chặn vòng lặp của tray-launcher
    match Command::new(program).spawn() {
        Ok(_) => println!("[TRAY] Da mo '{program}'"),
        Err(e) => eprintln!("[LOI] Khong mo duoc '{program}': {e}"),
    }
}

// --- 4. HÀM MAIN: DỰNG TRAY ICON & CHẠY VÒNG LẶP SỰ KIỆN ---

fn main() {
    // 1. Khởi tạo vòng lặp sự kiện OS (trên Windows là Win32 message loop)
    let event_loop = EventLoop::new();

    // 2. Tạo từng mục trong menu chuột phải (nhãn hiển thị, bật/tắt, phím tắt gợi ý)
    let item_notepad = MenuItem::new("Mo Notepad", true, None);
    let item_calc = MenuItem::new("Mo Calculator", true, None);
    let item_quit = MenuItem::new("Thoat", true, None);

    // Lưu lại ID của từng mục để đối chiếu khi người dùng click chuột
    let notepad_id = item_notepad.id().clone();
    let calc_id = item_calc.id().clone();
    let quit_id = item_quit.id().clone();

    // 3. Gom các mục vào Menu chính (có đường kẻ ngang phân tách nút Thoát)
    let tray_menu = Menu::new();
    tray_menu
        .append_items(&[
            &item_notepad,
            &item_calc,
            &PredefinedMenuItem::separator(), // Đường kẻ ngang phân cách
            &item_quit,
        ])
        .expect("Khong gan duoc menu");

    // 4. Dựng biểu tượng dưới khay hệ thống (giữ biến `_tray_icon` sống suốt chương trình,
    //    nếu bị drop thì biểu tượng sẽ biến mất ngay lập tức)
    let _tray_icon = TrayIconBuilder::new()
        .with_menu(Box::new(tray_menu))
        .with_tooltip("RustPC Tray Launcher") // Chữ hiện lên khi rê chuột vào icon
        .with_icon(create_default_icon())
        .build()
        .expect("Khong khoi tao duoc TrayIcon");

    println!("[TRAY] Dang chay duoi khay he thong Windows (goc duoi-phai thanh Taskbar).");
    println!("[TRAY] Click chuot phai vao icon xanh Cyan de mo menu.");

    // Kênh nhận sự kiện click menu toàn cục của tray-icon
    let menu_channel = MenuEvent::receiver();

    // 5. Chạy vòng lặp sự kiện chính
    event_loop.run(move |_event, _, control_flow| {
        // Ngủ tối đa 50ms mỗi nhịp -> gần như 0% CPU nhưng vẫn phản hồi click tức thì
        *control_flow = ControlFlow::WaitUntil(Instant::now() + Duration::from_millis(50));

        // Đọc sự kiện click menu (nếu có)
        if let Ok(event) = menu_channel.try_recv() {
            if event.id == notepad_id {
                launch_app("notepad.exe");
            } else if event.id == calc_id {
                launch_app("calc.exe");
            } else if event.id == quit_id {
                println!("[TRAY] Dang thoat...");
                *control_flow = ControlFlow::Exit; // Thoát sạch vòng lặp sự kiện
            }
        }
    });
}

// 4. Chạy và kiểm tra
// PowerShell

// cargo run
// Nhìn xuống góc dưới-phải thanh Taskbar (bấm mũi tên ^ nếu Windows ẩn icon mới): bạn sẽ thấy ô vuông màu xanh Cyan.

// Click chuột phải vào icon đó → chọn Mo Notepad, Mo Calculator để mở ứng dụng, và chọn Thoat để tắt chương trình sạch sẽ.

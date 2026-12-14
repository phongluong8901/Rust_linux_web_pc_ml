// --- 1. IMPORT CÁC THƯ VIỆN CẦN THIẾT ---
use enigo::{
    Button,     // Các nút chuột (Left, Right, Middle)
    Coordinate, // Hệ tọa độ: Abs (tuyệt đối trên màn hình) hoặc Rel (tương đối từ vị trí hiện tại)
    Direction,  // Trạng thái nhấn: Press (nhấn giữ), Release (nhả), Click (nhấn rồi nhả ngay)
    Enigo,      // Struct chính gửi lệnh điều khiển tới hệ điều hành
    Key,        // Các phím đặc biệt (Return, Control, Unicode, Backspace...)
    Keyboard,   // Trait cung cấp hàm .text() và .key()
    Mouse,      // Trait cung cấp hàm .move_mouse(), .button(), .location()
    Settings,   // Cấu hình mặc định khi khởi tạo Enigo
};
use std::env; // Đọc tham số dòng lệnh để chọn chế độ chạy thử
use std::thread; // Cho chương trình ngủ (delay) giữa các thao tác để giống người thật
use std::time::Duration;

// --- 2. HÀM ĐẾM NGƯỢC AN TOÀN ---
// Cho bạn 3 giây để click chuột vào cửa sổ Notepad trước khi Rust bắt đầu tự gõ phím
fn countdown(seconds: u64) {
    for s in (1..=seconds).rev() {
        println!("Bat dau sau {s} giay... (hay click vao cua so Notepad)");
        thread::sleep(Duration::from_secs(1));
    }
}

// --- 3. DEMO 1: TỰ ĐỘNG GÕ VĂN BẢN & NHẤN PHÍM ---
fn demo_type(enigo: &mut Enigo) -> Result<(), Box<dyn std::error::Error>> {
    countdown(3);

    // Gõ nguyên chuỗi văn bản vào cửa sổ đang được focus
    enigo.text("Xin chao! Dong nay duoc go tu dong bang Rust (enigo).")?;
    thread::sleep(Duration::from_millis(300));

    // Nhấn phím Enter để xuống dòng
    enigo.key(Key::Return, Direction::Click)?;
    thread::sleep(Duration::from_millis(300));

    // Gõ thêm dòng thứ 2 từng ký tự một cho giống tốc độ gõ tay
    let msg = "Toc do go tung ky tu mot...";
    for ch in msg.chars() {
        enigo.text(&ch.to_string())?;
        thread::sleep(Duration::from_millis(60));
    }
    enigo.key(Key::Return, Direction::Click)?;

    // Thử tổ hợp phím Ctrl + A (bôi đen toàn bộ văn bản vừa gõ)
    thread::sleep(Duration::from_millis(500));
    enigo.key(Key::Control, Direction::Press)?; // Nhấn giữ Ctrl
    enigo.key(Key::Unicode('a'), Direction::Click)?; // Bấm 'a'
    enigo.key(Key::Control, Direction::Release)?; // Nhả Ctrl (rất quan trọng, quên nhả sẽ bị kẹt phím!)

    println!("Hoan tat demo_type!");
    Ok(())
}

// --- 4. DEMO 2: DI CHUYỂN CHUỘT THEO HÌNH VUÔNG ---
fn demo_mouse(enigo: &mut Enigo) -> Result<(), Box<dyn std::error::Error>> {
    countdown(2);

    // Đọc tọa độ (x, y) hiện tại của con trỏ chuột trên màn hình
    let (start_x, start_y) = enigo.location()?;
    println!("Vi tri chuot ban dau: ({start_x}, {start_y})");

    // Di chuyển chuột tương đối (Rel) theo 4 cạnh hình vuông 150px
    let steps = [(150, 0), (0, 150), (-150, 0), (0, -150)];
    for (dx, dy) in steps {
        enigo.move_mouse(dx, dy, Coordinate::Rel)?;
        thread::sleep(Duration::from_millis(350));
    }

    // Thử click chuột trái 1 cái tại vị trí kết thúc
    enigo.button(Button::Left, Direction::Click)?;

    println!("Hoan tat demo_mouse!");
    Ok(())
}

// --- 5. HÀM MAIN ĐIỀU PHỐI ---
fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Khởi tạo đối tượng điều khiển với cấu hình mặc định
    let mut enigo = Enigo::new(&Settings::default())?;
    let args: Vec<String> = env::args().collect();

    match args.get(1).map(String::as_str) {
        None | Some("type") => demo_type(&mut enigo)?,
        Some("mouse") => demo_mouse(&mut enigo)?,
        Some(other) => {
            eprintln!("Lenh khong hop le: '{other}'. Ho tro: type | mouse");
        }
    }

    Ok(())
}

// 4. Chạy và kiểm tra
// Test tự động gõ phím (mở sẵn Notepad cho an toàn):

// PowerShell

// Start-Process notepad
// cargo run -- type
// Trong 3 giây đếm ngược, click chuột vào vùng trắng của Notepad — Rust sẽ tự gõ 2 dòng chữ rồi bấm Ctrl+A bôi đen toàn bộ.

// Test tự động di chuyển chuột:

// PowerShell

// cargo run -- mouse
// Con trỏ chuột sẽ tự chạy 1 vòng hình vuông 150x150px rồi click trái.

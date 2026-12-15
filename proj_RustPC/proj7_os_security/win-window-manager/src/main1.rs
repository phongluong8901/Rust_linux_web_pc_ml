use std::env; // Đọc tham số dòng lệnh người dùng gõ (vd: list, list code)
use windows::Win32::Foundation::{BOOL, HWND, LPARAM, RECT}; // Các kiểu dữ liệu chuẩn Win32: cờ đúng/sai, mã cửa sổ, tham số con trỏ, hình chữ nhật tọa độ
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows,              // Hàm Win32 duyệt qua toàn bộ cửa sổ đang tồn tại trên hệ thống
    GetWindowRect,            // Lấy tọa độ 4 cạnh (left, top, right, bottom) của 1 cửa sổ
    GetWindowTextLengthW,     // Lấy độ dài tiêu đề cửa sổ (tính bằng ký tự UTF-16)
    GetWindowTextW,           // Đọc nội dung tiêu đề cửa sổ dạng UTF-16
    GetWindowThreadProcessId, // Lấy Process ID (PID) của ứng dụng sở hữu cửa sổ
    IsWindowVisible,          // Kiểm tra cửa sổ có đang hiển thị hay đang bị ẩn
};

// Struct lưu thông tin gọn gàng của 1 cửa sổ sau khi đọc từ Win32 API
struct WindowInfo {
    hwnd: isize,   // Mã định danh duy nhất của cửa sổ (Window Handle)
    pid: u32,      // Mã tiến trình (Process ID) của phần mềm
    title: String, // Tiêu đề cửa sổ (đã đổi sang UTF-8 của Rust)
    x: i32,        // Tọa độ góc trên-trái theo trục ngang X
    y: i32,        // Tọa độ góc trên-trái theo trục dọc Y
    w: i32,        // Chiều rộng cửa sổ (pixel)
    h: i32,        // Chiều cao cửa sổ (pixel)
}

// Hàm callback bắt buộc có chữ ký `extern "system"` để Windows gọi lại cho từng cửa sổ
unsafe extern "system" fn enum_window_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    if !IsWindowVisible(hwnd).as_bool() {
        // Nếu cửa sổ đang ẩn (chạy ngầm của OS)
        return BOOL(1); // Trả về TRUE (1) để bỏ qua và duyệt cửa sổ tiếp theo
    }

    let len = GetWindowTextLengthW(hwnd); // Đếm số ký tự trong tiêu đề cửa sổ
    if len <= 0 {
        // Nếu cửa sổ không có tiêu đề
        return BOOL(1); // Bỏ qua, duyệt tiếp
    }

    let mut buf = vec![0_u16; (len + 1) as usize]; // Cấp phát mảng u16 chứa chuỗi UTF-16 (+1 cho ký tự kết thúc '\0')
    let copied = GetWindowTextW(hwnd, &mut buf); // Đọc tiêu đề từ Windows vào `buf`, trả về số ký tự thực tế đọc được
    if copied <= 0 {
        // Nếu đọc thất bại hoặc rỗng
        return BOOL(1); // Bỏ qua, duyệt tiếp
    }
    let title = String::from_utf16_lossy(&buf[..copied as usize]); // Chuyển mảng UTF-16 sang String UTF-8 của Rust

    let mut rect = RECT::default(); // Tạo struct RECT rỗng (left=0, top=0, right=0, bottom=0)
    let _ = GetWindowRect(hwnd, &mut rect); // Ghi tọa độ thực tế của cửa sổ vào `rect`
    let w = rect.right - rect.left; // Tính chiều rộng = cạnh phải - cạnh trái
    let h = rect.bottom - rect.top; // Tính chiều cao = cạnh dưới - cạnh trên

    if w <= 0 || h <= 0 {
        // Nếu cửa sổ có kích thước 0x0 (cửa sổ giả/ẩn)
        return BOOL(1); // Bỏ qua, duyệt tiếp
    }

    let mut pid = 0_u32; // Biến nhận Process ID
    GetWindowThreadProcessId(hwnd, Some(&mut pid)); // Hỏi Windows xem PID nào tạo ra cửa sổ `hwnd` này

    let list = &mut *(lparam.0 as *mut Vec<WindowInfo>); // Ép ngược con trỏ `lparam` về tham chiếu `&mut Vec<WindowInfo>`
    list.push(WindowInfo {
        // Đẩy thông tin cửa sổ vào danh sách kết quả
        hwnd: hwnd.0 as isize, // Lưu địa chỉ handle dưới dạng số nguyên isize để dễ in hex
        pid,                   // Lưu PID
        title,                 // Lưu tiêu đề UTF-8
        x: rect.left,          // Lưu tọa độ X
        y: rect.top,           // Lưu tọa độ Y
        w,                     // Lưu chiều rộng
        h,                     // Lưu chiều cao
    });

    BOOL(1) // Trả về TRUE (1) báo Windows tiếp tục gọi callback cho cửa sổ kế tiếp
}

// Hàm bọc an toàn để gọi `EnumWindows` và trả về `Vec<WindowInfo>`
fn list_visible_windows() -> Result<Vec<WindowInfo>, windows::core::Error> {
    let mut windows_list: Vec<WindowInfo> = Vec::new(); // Khởi tạo danh sách rỗng chứa kết quả
    unsafe {
        // Khối unsafe vì gọi thẳng FFI vào Win32 API của C/Windows
        EnumWindows(
            Some(enum_window_proc), // Truyền hàm callback ở trên cho Windows
            LPARAM(&mut windows_list as *mut Vec<WindowInfo> as isize), // Truyền địa chỉ bộ nhớ của `windows_list` qua LPARAM
        )?; // Dấu `?` trả lỗi ngay nếu Win32 gọi thất bại
    }
    Ok(windows_list) // Trả về danh sách toàn bộ cửa sổ đang hiển thị
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = env::args().collect(); // Gom toàn bộ tham số dòng lệnh thành Vec<String>
    let filter = args.get(2).map(|s| s.to_ascii_lowercase()); // Lấy từ khóa lọc (nếu có) và đổi sang chữ thường

    match args.get(1).map(String::as_str) {
        // Kiểm tra lệnh chính ở tham số thứ 1
        None | Some("list") => {
            // Mặc định hoặc gõ `list`
            let mut list = list_visible_windows()?; // Gọi Win32 lấy danh sách cửa sổ
            if let Some(ref kw) = filter {
                // Nếu người dùng có truyền từ khóa lọc
                list.retain(|w| w.title.to_ascii_lowercase().contains(kw)); // Chỉ giữ lại cửa sổ có tiêu đề chứa từ khóa
            }

            println!("Tim thay {} cua so dang mo:\n", list.len()); // In tổng số cửa sổ tìm được
            println!(
                "{:<10} | {:<7} | {:<18} | {}", // In dòng tiêu đề bảng căn lề trái
                "HWND", "PID", "Vi tri & Kich thuoc", "Tieu de cua so"
            );
            println!("{}", "-".repeat(86)); // In đường kẻ ngang phân cách

            for w in list {
                // Duyệt từng cửa sổ để in ra bảng
                let geom = format!("({},{}) {}x{}", w.x, w.y, w.w, w.h); // Ghép chuỗi tọa độ & kích thước
                let short_title: String = w.title.chars().take(42).collect(); // Cắt gọn tiêu đề tối đa 42 ký tự
                println!(
                    "0x{:08X} | {:<7} | {:<18} | {}", // In HWND dạng Hex 8 chữ số kèm PID, vị trí, tiêu đề
                    w.hwnd, w.pid, geom, short_title
                );
            }
        }
        Some(other) => {
            // Nếu gõ lệnh lạ
            eprintln!("Lenh khong hop le: '{other}'."); // Báo lỗi ra stderr
            eprintln!("Cach dung: cargo run -- list [tu_khoa_loc]"); // In hướng dẫn cách dùng
        }
    }

    Ok(()) // Kết thúc chương trình thành công
}

// 4. Chạy và kiểm tra
// # 1. Liệt kê toàn bộ cửa sổ đang mở trên Windows
// cargo run -- list

// # 2. Lọc riêng cửa sổ có chứa từ khóa (vd: Chrome, Code, PowerShell...)
// cargo run -- list code
